// crates/backend/src/services/live_room_redis.rs
//! Production LiveRoomBroker using `fred` against the self-hosted Redis.
//!
//! API adaptation notes (fred 10.1.0):
//! - Client type is `fred::clients::Client` (not `RedisClient`)
//! - Config type is `fred::types::config::Config` (not `RedisConfig`)
//! - Builder is in `fred::types::Builder` (re-exported in prelude)
//! - `client.publish(channel, payload)` returns `FredResult<i64>` — annotated
//! - `SubscriberClient::message_rx()` returns `tokio::sync::broadcast::Receiver<Message>`
//! - `zadd` takes `(key, options, ordering, changed, incr, values)` where values
//!   implements `TryInto<MultipleZaddValues>` — we pass `(score_f64, member_string)` tuple
//! - `client.set(key, value, expiration, options, get)` with `Expiration::EX(secs)`
//! - `client.exists(keys)` returns `FredResult<i64>` (count of existing keys)

use super::live_room::{
    BreakoutState, BrokerError, BrokerEvent, BrokerSubscription, HandRaiseEntry, LiveRoomBroker,
    PollState, PollVoteOutcome, PresenceEntry, SubscriptionTeardown, WhiteboardStroke,
};
use async_trait::async_trait;
use fred::clients::SubscriberClient;
use fred::interfaces::EventInterface;
use fred::prelude::{
    Builder, Client, ClientLike, Expiration, KeysInterface, ListInterface, LuaInterface,
    PubsubInterface, ReconnectPolicy, SetOptions, SortedSetsInterface, Value,
};
use fred::types::config::Config;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

// ── key helpers ────────────────────────────────────────────────────────────────

fn simple(id: Uuid) -> String {
    id.simple().to_string()
}

fn events_chan(session_id: Uuid) -> String {
    format!(
        "{ROOM_CHANNEL_PREFIX}{}{ROOM_CHANNEL_SUFFIX}",
        simple(session_id)
    )
}

fn legacy_presence_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:presence", simple(session_id))
}

/// Presence v2 stores stable user ids in the sorted set. The original format
/// stored the full JSON entry (including a changing heartbeat timestamp) as the
/// member, so every heartbeat inserted a duplicate and made later operations
/// O(room_size × heartbeats). A versioned key avoids misreading pre-deploy data;
/// active sockets reconnect after a backend rollout and populate v2.
fn presence_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:presence:v2", simple(session_id))
}

fn presence_details_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:presence:v2:details", simple(session_id))
}

fn queue_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:hand_queue", simple(session_id))
}

fn whiteboard_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:whiteboard", simple(session_id))
}

fn draw_open_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:draw_open", simple(session_id))
}

fn kicks_key(session_id: Uuid, user_id: Uuid) -> String {
    format!(
        "aulalite:room:{}:kicks:{}",
        simple(session_id),
        simple(user_id)
    )
}

/// JSON-serialized `PollState` for the session's currently-active poll.
fn poll_state_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:poll", simple(session_id))
}

/// SET of voter UUIDs for a specific poll (keyed by poll id so a replaced
/// poll's voters can't leak into a new poll).
fn poll_voters_key(session_id: Uuid, poll_id: Uuid) -> String {
    format!(
        "aulalite:room:{}:poll:{}:voters",
        simple(session_id),
        simple(poll_id)
    )
}

/// TTL guard so an abandoned poll (teacher closes the tab without ending it)
/// eventually evicts itself from Redis rather than lingering for the key's life.
const POLL_TTL_SECS: i64 = 6 * 3600;

/// JSON-serialized `BreakoutState` for the session's current breakout layout.
fn breakout_key(session_id: Uuid) -> String {
    format!("aulalite:room:{}:breakout", simple(session_id))
}

/// TTL guard so an abandoned breakout layout evicts itself if the teacher never
/// closes it (matches the poll TTL convention).
const BREAKOUT_TTL_SECS: i64 = 6 * 3600;

/// Longer than the maximum class duration, but finite so a process crash cannot
/// strand room presence forever when the normal end-of-class cleanup is missed.
const PRESENCE_TTL_SECS: i64 = 24 * 3600;

const PRESENCE_JOIN_SCRIPT: &str = r#"
redis.call('HSET', KEYS[2], ARGV[1], ARGV[3])
redis.call('ZADD', KEYS[1], ARGV[2], ARGV[1])
redis.call('EXPIRE', KEYS[1], ARGV[4])
redis.call('EXPIRE', KEYS[2], ARGV[4])
return 1
"#;

const PRESENCE_LEAVE_SCRIPT: &str = r#"
local removed = redis.call('ZREM', KEYS[1], ARGV[1])
redis.call('HDEL', KEYS[2], ARGV[1])
return removed
"#;

const PRESENCE_LIST_SCRIPT: &str = r#"
local members = redis.call('ZRANGE', KEYS[1], 0, -1, 'WITHSCORES')
local result = {}
for i = 1, #members, 2 do
    local detail = redis.call('HGET', KEYS[2], members[i])
    if detail then
        result[#result + 1] = detail
        result[#result + 1] = members[i + 1]
    end
end
return result
"#;

const PRESENCE_EVICT_SCRIPT: &str = r#"
local members = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1])
if #members == 0 then
    return 0
end
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', ARGV[1])
redis.call('HDEL', KEYS[2], unpack(members))
return #members
"#;

/// ARGV[3] is a TTL in seconds. Without it an abandoned room (teacher closes
/// the tab, or the session is ended by the auto-end sweep, which never calls
/// `clear_room_state`) strands the whole stroke history in Redis forever.
const WHITEBOARD_APPEND_SCRIPT: &str = r#"
redis.call('RPUSH', KEYS[1], ARGV[1])
redis.call('LTRIM', KEYS[1], -tonumber(ARGV[2]), -1)
redis.call('EXPIRE', KEYS[1], ARGV[3])
return 1
"#;

/// Validate, deduplicate, and tally a poll vote in one Redis operation. The
/// former GET/SADD/EXPIRE/SET sequence could lose increments when many students
/// voted at once because each writer replaced the whole JSON count vector.
const POLL_VOTE_SCRIPT: &str = r#"
local raw = redis.call('GET', KEYS[1])
if not raw then
    return {-1}
end

local decoded, state = pcall(cjson.decode, raw)
local option = tonumber(ARGV[3])
if not decoded
    or state.poll_id ~= ARGV[1]
    or not option
    or option < 1
    or option > tonumber(state.num_options) then
    return {-1}
end

local added = redis.call('SADD', KEYS[2], ARGV[2])
redis.call('EXPIRE', KEYS[2], ARGV[4])
if added == 1 then
    state.counts[option] = (tonumber(state.counts[option]) or 0) + 1
    redis.call('SET', KEYS[1], cjson.encode(state), 'EX', ARGV[4])
end

return {added, cjson.encode(state.counts)}
"#;

fn decode_presence(detail: &str, last_seen_ms: i64) -> Result<PresenceEntry, BrokerError> {
    let mut entry: PresenceEntry = serde_json::from_str(detail)
        .map_err(|e| BrokerError::Payload(format!("presence decode: {e}")))?;
    // The sorted-set score is authoritative and changes on every heartbeat;
    // keeping the hash payload stable makes heartbeat a single O(log N) ZADD.
    entry.last_seen_ms = last_seen_ms;
    Ok(entry)
}

// ── in-process fan-out registry ────────────────────────────────────────────────

/// The single glob the process-wide subscriber watches. Every channel produced
/// by `events_chan` matches it, so one Redis connection serves every socket on
/// this process — the previous design opened a dedicated subscriber connection
/// (and a pump task) per WebSocket, so a 200-student class cost 200 Redis
/// connections for one room.
const ROOM_EVENTS_PATTERN: &str = "aulalite:room:*:events";

/// Shared prefix of a room events channel. `events_chan` builds with it and
/// `session_from_events_chan` strips it back off.
const ROOM_CHANNEL_PREFIX: &str = "aulalite:room:";
const ROOM_CHANNEL_SUFFIX: &str = ":events";

/// Buffer depth of one socket's event queue. Matches the previous per-socket
/// channel. Delivery is a non-blocking `try_send`: a socket that cannot keep up
/// loses events rather than stalling the one shared pump for the whole process.
const SOCKET_CHANNEL_CAPACITY: usize = 64;

/// Backoff bounds for rebuilding the shared subscriber if its client stops for
/// good (fred's own reconnect policy handles ordinary connection drops).
const SUBSCRIBER_MIN_BACKOFF: Duration = Duration::from_millis(250);
const SUBSCRIBER_MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Cap on the courtesy `QUIT` sent to a stopped subscriber before it is
/// replaced: with a reconnect policy in play a command can wait on the server
/// coming back, and nothing may delay rebuilding the fan-out that long.
const SUBSCRIBER_QUIT_TIMEOUT: Duration = Duration::from_secs(5);

/// How often the shared subscription is re-asserted. `PSUBSCRIBE` on a pattern
/// that is already subscribed is a no-op, so re-issuing it on a timer costs one
/// command per interval and self-heals any state where the subscription was
/// lost without a reconnect notification this task could see — the one failure
/// that would otherwise silence every live room on the process indefinitely.
const SUBSCRIPTION_AUDIT: Duration = Duration::from_secs(15);

/// Recover the session id from an events channel name, or `None` when the
/// channel is not one of ours — Redis globs let `*` span `:` too, so
/// `ROOM_EVENTS_PATTERN` can deliver channels this does not accept.
fn session_from_events_chan(channel: &str) -> Option<Uuid> {
    let rest = channel.strip_prefix(ROOM_CHANNEL_PREFIX)?;
    let id = rest.strip_suffix(ROOM_CHANNEL_SUFFIX)?;
    Uuid::parse_str(id).ok()
}

/// One subscribed socket. `id` is process-unique so a drop removes exactly the
/// socket that left, even when the same room holds several sockets.
struct RoomSocket {
    id: u64,
    tx: mpsc::Sender<BrokerEvent>,
}

/// Which sockets on this process are currently in which room. Populated by
/// `subscribe`, drained by `RoomRegistration::drop`, read by the shared pump.
#[derive(Default)]
struct RoomFanout {
    rooms: Mutex<HashMap<Uuid, Vec<RoomSocket>>>,
    next_socket_id: AtomicU64,
}

impl RoomFanout {
    /// Every critical section below is lock-only (no `.await` while held), so
    /// recovering a poisoned guard is safe — and far better than leaving every
    /// live room on the process permanently broken after one unrelated panic.
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Vec<RoomSocket>>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Attach a new socket to `session_id`, returning its event receiver plus
    /// the handle whose drop detaches it again. An associated function because
    /// the registration needs to hold its own `Arc` to the registry.
    fn register(
        this: &Arc<Self>,
        session_id: Uuid,
    ) -> (mpsc::Receiver<BrokerEvent>, RoomRegistration) {
        let (tx, rx) = mpsc::channel(SOCKET_CHANNEL_CAPACITY);
        let socket_id = this.next_socket_id.fetch_add(1, Ordering::Relaxed);
        this.lock()
            .entry(session_id)
            .or_default()
            .push(RoomSocket { id: socket_id, tx });
        (
            rx,
            RoomRegistration {
                fanout: Arc::clone(this),
                session_id,
                socket_id,
            },
        )
    }

    /// Detach one socket. The last leaver also drops the room's map entry so
    /// the registry cannot grow without bound over a server's lifetime.
    fn unregister(&self, session_id: Uuid, socket_id: u64) {
        let mut rooms = self.lock();
        let Some(sockets) = rooms.get_mut(&session_id) else {
            return;
        };
        sockets.retain(|socket| socket.id != socket_id);
        if sockets.is_empty() {
            rooms.remove(&session_id);
        }
    }

    /// Cheap pre-check so the pump can skip decoding events for rooms that have
    /// no socket on this process (every replica sees every room's traffic).
    fn has_room(&self, session_id: Uuid) -> bool {
        self.lock().contains_key(&session_id)
    }

    /// Fan one event out to the sockets currently in `session_id` — and only
    /// those, so a message for room A can never reach a socket in room B.
    /// Returns how many sockets accepted it.
    fn deliver(&self, session_id: Uuid, event: &BrokerEvent) -> usize {
        let mut rooms = self.lock();
        let Some(sockets) = rooms.get_mut(&session_id) else {
            return 0;
        };
        let mut delivered = 0usize;
        sockets.retain(|socket| match socket.tx.try_send(event.clone()) {
            Ok(()) => {
                delivered += 1;
                true
            }
            // A backed-up socket keeps its slot: dropping one event beats
            // blocking the shared pump for every other room on the process.
            Err(mpsc::error::TrySendError::Full(_)) => {
                tracing::warn!(%session_id, "live-room socket queue full; dropping event");
                true
            }
            // The WebSocket went away without its registration being dropped
            // yet (or between the two); prune it now.
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        });
        if sockets.is_empty() {
            rooms.remove(&session_id);
        }
        delivered
    }

    #[cfg(test)]
    fn room_count(&self) -> usize {
        self.lock().len()
    }

    #[cfg(test)]
    fn socket_count(&self, session_id: Uuid) -> usize {
        self.lock().get(&session_id).map_or(0, Vec::len)
    }
}

/// Handle held by one socket's `BrokerSubscription`. Dropping the subscription
/// drops this, which deregisters the socket from the shared registry.
struct RoomRegistration {
    fanout: Arc<RoomFanout>,
    session_id: Uuid,
    socket_id: u64,
}

impl Drop for RoomRegistration {
    fn drop(&mut self) {
        self.fanout.unregister(self.session_id, self.socket_id);
    }
}

impl SubscriptionTeardown for RoomRegistration {}

/// Decode one raw pubsub payload and hand it to the room's sockets. Split out
/// of the pump (and kept free of `fred::protocol` types) so the whole
/// channel-parse → decode → fan-out path is unit-testable without Redis.
fn dispatch_event(fanout: &RoomFanout, channel: &str, payload: Value) -> usize {
    let Some(session_id) = session_from_events_chan(channel) else {
        return 0;
    };
    // Skip the JSON decode entirely for rooms nobody on this process is in.
    if !fanout.has_room(session_id) {
        return 0;
    }
    let Some(raw) = payload.into_string() else {
        return 0;
    };
    match serde_json::from_str::<BrokerEvent>(&raw) {
        Ok(event) => fanout.deliver(session_id, &event),
        Err(error) => {
            tracing::warn!(%session_id, %error, "undecodable live-room event");
            0
        }
    }
}

// ── broker struct ──────────────────────────────────────────────────────────────

/// Production broker backed by a self-hosted Redis instance.
///
/// Clone is cheap — the inner `fred::clients::Client` is an `Arc`-wrapped handle.
#[derive(Clone)]
pub struct RedisLiveRoomBroker {
    client: Arc<Client>,
    fanout: Arc<RoomFanout>,
}

impl RedisLiveRoomBroker {
    /// Connect to Redis at `url` (e.g. `"redis://127.0.0.1:6379"`).
    ///
    /// Also opens the process's single pubsub subscriber and spawns the one
    /// task that fans received messages out to the sockets in each room.
    pub async fn connect(url: impl Into<String>) -> Result<Self, BrokerError> {
        let url = url.into();
        let config = Config::from_url(&url)
            .map_err(|e| BrokerError::Transport(format!("redis url parse: {e}")))?;
        let client = Builder::from_config(config)
            .build()
            .map_err(|e| BrokerError::Transport(format!("redis build: {e}")))?;
        client
            .init()
            .await
            .map_err(|e| BrokerError::Transport(format!("redis connect: {e}")))?;

        let url = Arc::new(url);
        let fanout = Arc::new(RoomFanout::default());
        // Established before `connect` returns so a socket that subscribes
        // immediately afterwards cannot miss an event published to it.
        let subscriber = Self::start_subscriber(&url).await?;
        tokio::spawn(run_fanout(url, Arc::clone(&fanout), subscriber));

        Ok(Self {
            client: Arc::new(client),
            fanout,
        })
    }

    /// Build, connect, and `psubscribe` the one shared `SubscriberClient` (a
    /// subscriber blocks its connection for pubsub, so it cannot be the same
    /// connection as the command client).
    async fn start_subscriber(url: &str) -> Result<SubscriberClient, BrokerError> {
        let config = Config::from_url(url)
            .map_err(|e| BrokerError::Transport(format!("redis url parse: {e}")))?;
        let mut builder = Builder::from_config(config);
        // `max_attempts = 0` means retry forever: there is exactly one
        // subscriber per process now, so giving up on it would silently kill
        // the realtime feed of every live room at once. Only the subscriber
        // gets a policy — the command client keeps failing fast so request
        // handlers surface a Redis outage instead of hanging on it.
        builder.set_policy(ReconnectPolicy::new_exponential(0, 100, 10_000, 2));
        let subscriber = builder
            .build_subscriber_client()
            .map_err(|e| BrokerError::Transport(format!("subscriber build: {e}")))?;
        drop(
            subscriber
                .init()
                .await
                .map_err(|e| BrokerError::Transport(format!("subscriber init: {e}")))?,
        );
        subscriber
            .psubscribe(ROOM_EVENTS_PATTERN)
            .await
            .map_err(|e| BrokerError::Transport(format!("psubscribe: {e}")))?;
        Ok(subscriber)
    }

    /// Read the session's active poll state, or `None` when there is no poll.
    async fn read_poll_state(&self, session_id: Uuid) -> Result<Option<PollState>, BrokerError> {
        let raw: Option<fred::prelude::Value> =
            self.client
                .get(poll_state_key(session_id))
                .await
                .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let Some(s) = raw.and_then(|v| v.into_string()) else {
            return Ok(None);
        };
        let state: PollState = serde_json::from_str(&s)
            .map_err(|e| BrokerError::Payload(format!("poll decode: {e}")))?;
        Ok(Some(state))
    }
}

// ── shared subscriber pump ─────────────────────────────────────────────────────

/// Own the process's single subscriber for the life of the broker: pump its
/// messages into the registry, and rebuild the whole client if it ever stops.
///
/// Ordinary connection drops are handled inside `pump_subscriber` (fred
/// reconnects, we re-`psubscribe`). This outer loop only runs when the client
/// itself has been shut down — with one subscriber for the process, letting
/// that be terminal would take every live room down at once.
async fn run_fanout(url: Arc<String>, fanout: Arc<RoomFanout>, initial: SubscriberClient) {
    let mut subscriber = initial;
    let mut backoff = SUBSCRIBER_MIN_BACKOFF;
    loop {
        pump_subscriber(&subscriber, &fanout).await;
        tracing::error!("live-room fan-out subscriber stopped; rebuilding");
        // Best effort, and bounded: release the old connection before opening
        // a new one, but never let the teardown itself stall the rebuild.
        let _ = tokio::time::timeout(SUBSCRIBER_QUIT_TIMEOUT, subscriber.quit()).await;
        loop {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(SUBSCRIBER_MAX_BACKOFF);
            match RedisLiveRoomBroker::start_subscriber(&url).await {
                Ok(next) => {
                    subscriber = next;
                    backoff = SUBSCRIBER_MIN_BACKOFF;
                    tracing::info!("live-room fan-out subscriber re-established");
                    break;
                }
                Err(error) => {
                    tracing::error!(%error, "live-room fan-out subscriber rebuild failed");
                }
            }
        }
    }
}

/// Pump one subscriber until its message stream closes for good, re-issuing the
/// `PSUBSCRIBE` after every reconnect (fred restores the connection but not the
/// subscription).
async fn pump_subscriber(subscriber: &SubscriberClient, fanout: &RoomFanout) {
    let mut msg_rx = subscriber.message_rx();
    let mut reconnect_rx = subscriber.reconnect_rx();
    // The first tick resolves immediately, which also re-asserts the
    // subscription on entry — closing the gap between `start_subscriber`
    // issuing its `PSUBSCRIBE` and this task registering `reconnect_rx`.
    let mut audit = tokio::time::interval(SUBSCRIPTION_AUDIT);
    audit.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            message = msg_rx.recv() => match message {
                Ok(message) => {
                    dispatch_event(fanout, &message.channel, message.value);
                }
                // Lagging is recoverable: the broadcast buffer dropped `n`
                // messages because the pump fell behind. Keep pumping — going
                // terminal here would end every room's feed on this process.
                Err(broadcast::error::RecvError::Lagged(dropped)) => {
                    tracing::warn!(dropped, "live-room fan-out subscriber lagged");
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            reconnected = reconnect_rx.recv() => match reconnected {
                // fred restores the connection but not the subscription, so
                // every reconnect needs a fresh `PSUBSCRIBE`. A missed
                // notification is treated like a seen one.
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    tracing::info!("live-room fan-out reconnected; re-subscribing");
                    resubscribe(subscriber).await;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = audit.tick() => resubscribe(subscriber).await,
        }
    }
}

/// Re-assert the room pattern subscription. `PSUBSCRIBE` on an already-watched
/// pattern is a no-op, so this is safe to run on a timer as well as after a
/// reconnect.
async fn resubscribe(subscriber: &SubscriberClient) {
    if let Err(error) = subscriber.psubscribe(ROOM_EVENTS_PATTERN).await {
        tracing::error!(%error, "live-room fan-out re-subscribe failed");
    }
}

// ── trait impl ─────────────────────────────────────────────────────────────────

#[async_trait]
impl LiveRoomBroker for RedisLiveRoomBroker {
    async fn healthz(&self) -> Result<(), BrokerError> {
        // A read of a dedicated nonexistent key is side-effect free while still
        // exercising the multiplexed Redis connection end to end.
        let _: Option<fred::prelude::Value> = self
            .client
            .get("aulalite:healthz")
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    // ── publish / subscribe ──────────────────────────────────────────────────

    async fn publish(&self, session_id: Uuid, event: BrokerEvent) -> Result<(), BrokerError> {
        let payload =
            serde_json::to_string(&event).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let chan = events_chan(session_id);
        // publish returns i64 (number of subscribers that received it); we discard
        let _: i64 = self
            .client
            .publish(chan, payload)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    /// Attach this socket to the process-wide fan-out registry. No Redis
    /// connection and no task is created per socket: the single subscriber
    /// opened in `connect` already receives every room's events, and the
    /// returned subscription's teardown handle detaches the socket again.
    async fn subscribe(&self, session_id: Uuid) -> Result<BrokerSubscription, BrokerError> {
        let (rx, registration) = RoomFanout::register(&self.fanout, session_id);
        Ok(BrokerSubscription::with_teardown(
            rx,
            Box::new(registration),
        ))
    }

    // ── presence ─────────────────────────────────────────────────────────────

    async fn presence_join(
        &self,
        session_id: Uuid,
        entry: PresenceEntry,
    ) -> Result<(), BrokerError> {
        let user_id = simple(entry.user_id);
        let score = entry.last_seen_ms.to_string();
        let member =
            serde_json::to_string(&entry).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let _: i64 = self
            .client
            .eval(
                PRESENCE_JOIN_SCRIPT,
                vec![presence_key(session_id), presence_details_key(session_id)],
                vec![user_id, score, member, PRESENCE_TTL_SECS.to_string()],
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn presence_heartbeat(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        // Stable user-id members let a heartbeat update one score in O(log N),
        // instead of reading/deserializing the full room and appending a new
        // timestamped JSON member on every heartbeat.
        let _: i64 = self
            .client
            .zadd(
                presence_key(session_id),
                Some(SetOptions::XX),
                None,
                false,
                false,
                (
                    chrono::Utc::now().timestamp_millis() as f64,
                    simple(user_id),
                ),
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn presence_leave(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        let _: i64 = self
            .client
            .eval(
                PRESENCE_LEAVE_SCRIPT,
                vec![presence_key(session_id), presence_details_key(session_id)],
                vec![simple(user_id)],
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn presence_count(&self, session_id: Uuid) -> Result<u32, BrokerError> {
        let key = presence_key(session_id);
        let count: i64 = self
            .client
            .zcard(key)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(count as u32)
    }

    async fn presence_list(&self, session_id: Uuid) -> Result<Vec<PresenceEntry>, BrokerError> {
        // Fetch the consistent sorted-set/hash snapshot in one round trip.
        let raw: Vec<fred::prelude::Value> = self
            .client
            .eval(
                PRESENCE_LIST_SCRIPT,
                vec![presence_key(session_id), presence_details_key(session_id)],
                Vec::<String>::new(),
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        if !raw.len().is_multiple_of(2) {
            return Err(BrokerError::Payload(
                "odd presence snapshot response".into(),
            ));
        }
        let mut entries = Vec::with_capacity(raw.len() / 2);
        let mut values = raw.into_iter();
        while let Some(detail) = values.next() {
            let detail = detail
                .into_string()
                .ok_or_else(|| BrokerError::Payload("non-string presence detail".into()))?;
            let score = values
                .next()
                .and_then(|value| value.as_i64())
                .ok_or_else(|| BrokerError::Payload("invalid presence score".into()))?;
            entries.push(decode_presence(&detail, score)?);
        }
        Ok(entries)
    }

    async fn presence_evict_stale(
        &self,
        session_id: Uuid,
        older_than_ms: i64,
    ) -> Result<u32, BrokerError> {
        let count: i64 = self
            .client
            .eval(
                PRESENCE_EVICT_SCRIPT,
                vec![presence_key(session_id), presence_details_key(session_id)],
                vec![older_than_ms.to_string()],
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(count as u32)
    }

    // ── hand queue ────────────────────────────────────────────────────────────

    async fn hand_raise(&self, session_id: Uuid, user_id: Uuid) -> Result<u32, BrokerError> {
        // Idempotent: only push if not already queued
        let existing = self.hand_queue(session_id).await?;
        if existing.iter().any(|e| e.user_id == user_id) {
            return Ok(existing.len() as u32);
        }
        let entry = HandRaiseEntry {
            user_id,
            display_name: String::new(),
            raised_at_ms: chrono::Utc::now().timestamp_millis(),
        };
        let payload =
            serde_json::to_string(&entry).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let key = queue_key(session_id);
        let new_len: i64 = self
            .client
            .rpush(key.clone(), payload)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        // Bound the queue's lifetime. `clear_room_state` only runs on an
        // explicit end-class, so without a TTL a room that is auto-ended (or
        // simply abandoned) strands its hand queue forever. Best-effort: the
        // push already succeeded, so an EXPIRE failure must not fail the raise.
        let _: Result<i64, _> = self.client.expire(key, PRESENCE_TTL_SECS, None).await;
        Ok(new_len as u32)
    }

    async fn hand_lower(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        let entries = self.hand_queue(session_id).await?;
        let key = queue_key(session_id);
        for entry in entries.into_iter().filter(|e| e.user_id == user_id) {
            let payload =
                serde_json::to_string(&entry).map_err(|e| BrokerError::Payload(e.to_string()))?;
            // lrem(key, count=1, element) — removes first occurrence
            let _: i64 = self
                .client
                .lrem(key.clone(), 1, payload)
                .await
                .map_err(|e| BrokerError::Transport(e.to_string()))?;
        }
        Ok(())
    }

    async fn hand_queue(&self, session_id: Uuid) -> Result<Vec<HandRaiseEntry>, BrokerError> {
        let key = queue_key(session_id);
        let raw: Vec<fred::prelude::Value> = self
            .client
            .lrange(key, 0, -1)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let mut entries = Vec::with_capacity(raw.len());
        for v in raw {
            let s = v
                .into_string()
                .ok_or_else(|| BrokerError::Payload("non-string lrange element".into()))?;
            let entry: HandRaiseEntry = serde_json::from_str(&s)
                .map_err(|e| BrokerError::Payload(format!("hand_queue decode: {e}")))?;
            entries.push(entry);
        }
        Ok(entries)
    }

    // ── kick ──────────────────────────────────────────────────────────────────

    async fn kick_set(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        ttl: Duration,
    ) -> Result<(), BrokerError> {
        let key = kicks_key(session_id, user_id);
        let secs = ttl.as_secs().max(1) as i64;
        // set(key, value, expiration, options, get)
        let _: fred::prelude::Value = self
            .client
            .set(key, "1", Some(Expiration::EX(secs)), None, false)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn is_kicked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, BrokerError> {
        let key = kicks_key(session_id, user_id);
        let count: i64 = self
            .client
            .exists(key)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(count > 0)
    }

    // ── whiteboard history ───────────────────────────────────────────────────

    async fn whiteboard_append(
        &self,
        session_id: Uuid,
        stroke: WhiteboardStroke,
    ) -> Result<(), BrokerError> {
        let key = whiteboard_key(session_id);
        let payload =
            serde_json::to_string(&stroke).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let _: i64 = self
            .client
            .eval(
                WHITEBOARD_APPEND_SCRIPT,
                vec![key],
                vec![
                    payload,
                    crate::services::live_room::MAX_WHITEBOARD_STROKES.to_string(),
                    PRESENCE_TTL_SECS.to_string(),
                ],
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn whiteboard_remove_last(
        &self,
        session_id: Uuid,
    ) -> Result<Option<String>, BrokerError> {
        let key = whiteboard_key(session_id);
        let raw: Option<fred::prelude::Value> = self
            .client
            .rpop(key, None)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let Some(raw) = raw else { return Ok(None) };
        let s = raw
            .into_string()
            .ok_or_else(|| BrokerError::Payload("non-string rpop element".into()))?;
        let stroke: WhiteboardStroke = serde_json::from_str(&s)
            .map_err(|e| BrokerError::Payload(format!("whiteboard decode: {e}")))?;
        Ok(Some(stroke.id))
    }

    async fn whiteboard_remove_last_by_author(
        &self,
        session_id: Uuid,
        author: Uuid,
    ) -> Result<Option<crate::services::live_room::WhiteboardStroke>, BrokerError> {
        // Strokes are stored as serialized JSON list elements, oldest first.
        // Re-read the list, find the LAST element authored by `author`, then
        // LREM that exact serialized value with count = -1 (remove the last
        // occurrence, walking from the tail) so the most-recent stroke is the
        // one dropped even when an identical serialization appears earlier.
        let key = whiteboard_key(session_id);
        let raw: Vec<fred::prelude::Value> = self
            .client
            .lrange(key.clone(), 0, -1)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let mut found: Option<(String, crate::services::live_room::WhiteboardStroke)> = None;
        for v in raw {
            let Some(s) = v.into_string() else {
                continue;
            };
            let stroke: crate::services::live_room::WhiteboardStroke =
                match serde_json::from_str(&s) {
                    Ok(stroke) => stroke,
                    Err(_) => continue,
                };
            if stroke.author == Some(author) {
                // Keep overwriting so the final hit is the most-recent stroke.
                found = Some((s, stroke));
            }
        }
        let Some((serialized, stroke)) = found else {
            return Ok(None);
        };
        let removed: i64 = self
            .client
            .lrem(key, -1, serialized)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        if removed > 0 {
            Ok(Some(stroke))
        } else {
            Ok(None)
        }
    }

    async fn whiteboard_remove_by_id(
        &self,
        session_id: Uuid,
        stroke_id: &str,
    ) -> Result<bool, BrokerError> {
        // Strokes are stored as serialized JSON list elements. Re-read the
        // list, find the matching element by its decoded id, then LREM that
        // exact serialized value (count = 0 removes all occurrences, of which
        // there is at most one since ids are unique).
        let key = whiteboard_key(session_id);
        let raw: Vec<fred::prelude::Value> = self
            .client
            .lrange(key.clone(), 0, -1)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        for v in raw {
            let Some(s) = v.into_string() else {
                continue;
            };
            let stroke: WhiteboardStroke = match serde_json::from_str(&s) {
                Ok(stroke) => stroke,
                Err(_) => continue,
            };
            if stroke.id == stroke_id {
                let removed: i64 = self
                    .client
                    .lrem(key, 0, s)
                    .await
                    .map_err(|e| BrokerError::Transport(e.to_string()))?;
                return Ok(removed > 0);
            }
        }
        Ok(false)
    }

    async fn whiteboard_strokes(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<WhiteboardStroke>, BrokerError> {
        let key = whiteboard_key(session_id);
        let raw: Vec<fred::prelude::Value> = self
            .client
            .lrange(key, 0, -1)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let mut strokes = Vec::with_capacity(raw.len());
        for v in raw {
            let s = v
                .into_string()
                .ok_or_else(|| BrokerError::Payload("non-string lrange element".into()))?;
            let stroke: WhiteboardStroke = serde_json::from_str(&s)
                .map_err(|e| BrokerError::Payload(format!("whiteboard decode: {e}")))?;
            strokes.push(stroke);
        }
        Ok(strokes)
    }

    async fn whiteboard_clear(&self, session_id: Uuid) -> Result<(), BrokerError> {
        let _: i64 = self
            .client
            .del(whiteboard_key(session_id))
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    // ── draw permission flag ───────────────────────────────────────────────

    async fn set_draw_open(&self, session_id: Uuid, open: bool) -> Result<(), BrokerError> {
        let key = draw_open_key(session_id);
        // Store "1"/"0" under the same 24h guard as presence. `clear_room_state`
        // normally deletes it on end-class, but an auto-ended or abandoned room
        // never gets that call, so an unexpiring flag would leak forever.
        let _: fred::prelude::Value = self
            .client
            .set(
                key,
                if open { "1" } else { "0" },
                Some(Expiration::EX(PRESENCE_TTL_SECS)),
                None,
                false,
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn draw_open(&self, session_id: Uuid) -> Result<bool, BrokerError> {
        let key = draw_open_key(session_id);
        let raw: Option<fred::prelude::Value> = self
            .client
            .get(key)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        // Absent flag → teacher-only (false). Any value other than "1" is false.
        Ok(raw
            .and_then(|v| v.into_string())
            .map(|s| s == "1")
            .unwrap_or(false))
    }

    async fn clear_room_state(&self, session_id: Uuid) -> Result<(), BrokerError> {
        // Drop the active poll first (its voter set is keyed by poll id, so we
        // read the state to learn the id before deleting). Best-effort: a read
        // failure must not block the rest of the room teardown.
        if let Ok(Some(state)) = self.read_poll_state(session_id).await {
            let _: Result<i64, _> = self
                .client
                .del(poll_voters_key(session_id, state.poll_id))
                .await;
        }
        let keys = vec![
            whiteboard_key(session_id),
            presence_key(session_id),
            presence_details_key(session_id),
            legacy_presence_key(session_id),
            queue_key(session_id),
            draw_open_key(session_id),
            poll_state_key(session_id),
            breakout_key(session_id),
        ];
        let _: i64 = self
            .client
            .del(keys)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    // ── in-class polls (ephemeral) ──────────────────────────────────────────

    async fn poll_start(
        &self,
        session_id: Uuid,
        poll_id: Uuid,
        num_options: usize,
    ) -> Result<(), BrokerError> {
        // Replace any prior poll: drop the previous voter set so a new poll
        // starts clean, then write the fresh state with a TTL guard.
        if let Ok(Some(prev)) = self.read_poll_state(session_id).await {
            let _: Result<i64, _> = self
                .client
                .del(poll_voters_key(session_id, prev.poll_id))
                .await;
        }
        let state = PollState {
            poll_id,
            num_options,
            counts: vec![0; num_options],
        };
        let payload =
            serde_json::to_string(&state).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let _: fred::prelude::Value = self
            .client
            .set(
                poll_state_key(session_id),
                payload,
                Some(Expiration::EX(POLL_TTL_SECS)),
                None,
                false,
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }

    async fn poll_vote(
        &self,
        session_id: Uuid,
        poll_id: Uuid,
        user_id: Uuid,
        option_index: usize,
    ) -> Result<Option<PollVoteOutcome>, BrokerError> {
        let raw: Vec<fred::prelude::Value> = self
            .client
            .eval(
                POLL_VOTE_SCRIPT,
                vec![
                    poll_state_key(session_id),
                    poll_voters_key(session_id, poll_id),
                ],
                vec![
                    poll_id.to_string(),
                    simple(user_id),
                    (option_index + 1).to_string(),
                    POLL_TTL_SECS.to_string(),
                ],
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let status = raw.first().and_then(|value| value.as_i64()).unwrap_or(-1);
        if status < 0 {
            return Ok(None);
        }
        let counts_json = raw
            .get(1)
            .and_then(|value| value.clone().into_string())
            .ok_or_else(|| BrokerError::Payload("poll vote missing tally".into()))?;
        let counts: Vec<u32> = serde_json::from_str(&counts_json)
            .map_err(|e| BrokerError::Payload(format!("poll tally decode: {e}")))?;
        Ok(Some(PollVoteOutcome {
            counted: status == 1,
            counts,
        }))
    }

    async fn poll_end(
        &self,
        session_id: Uuid,
        poll_id: Uuid,
    ) -> Result<Option<Vec<u32>>, BrokerError> {
        let Some(state) = self.read_poll_state(session_id).await? else {
            return Ok(None);
        };
        if state.poll_id != poll_id {
            return Ok(None);
        }
        // Drop both the state and the voter set.
        let _: i64 = self
            .client
            .del(vec![
                poll_state_key(session_id),
                poll_voters_key(session_id, poll_id),
            ])
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(Some(state.counts))
    }

    // ── breakout rooms (ephemeral) ──────────────────────────────────────────

    async fn breakout_get(&self, session_id: Uuid) -> Result<BreakoutState, BrokerError> {
        let raw: Option<fred::prelude::Value> = self
            .client
            .get(breakout_key(session_id))
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        let Some(s) = raw.and_then(|v| v.into_string()) else {
            return Ok(BreakoutState::default());
        };
        let state: BreakoutState = serde_json::from_str(&s)
            .map_err(|e| BrokerError::Payload(format!("breakout decode: {e}")))?;
        Ok(state)
    }

    async fn breakout_set(
        &self,
        session_id: Uuid,
        state: BreakoutState,
    ) -> Result<(), BrokerError> {
        let payload =
            serde_json::to_string(&state).map_err(|e| BrokerError::Payload(e.to_string()))?;
        let _: fred::prelude::Value = self
            .client
            .set(
                breakout_key(session_id),
                payload,
                Some(Expiration::EX(BREAKOUT_TTL_SECS)),
                None,
                false,
            )
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_keys_are_versioned_away_from_legacy_json_members() {
        let session = Uuid::nil();
        assert_ne!(presence_key(session), legacy_presence_key(session));
        assert!(presence_key(session).ends_with(":presence:v2"));
        assert!(presence_details_key(session).ends_with(":presence:v2:details"));
    }

    #[test]
    fn sorted_set_score_overrides_stale_presence_payload_timestamp() {
        let user_id = Uuid::new_v4();
        let detail = serde_json::to_string(&PresenceEntry {
            user_id,
            display_name: "Ada".into(),
            role: "teacher".into(),
            last_seen_ms: 10,
        })
        .unwrap();

        let decoded = decode_presence(&detail, 42).unwrap();
        assert_eq!(decoded.user_id, user_id);
        assert_eq!(decoded.display_name, "Ada");
        assert_eq!(decoded.last_seen_ms, 42);
    }

    // ── shared-subscriber fan-out registry ───────────────────────────────────
    //
    // These cover the in-process half of the single-subscriber design: no
    // Redis, no runtime. The registry is what replaced one subscriber
    // connection (and one task) per WebSocket.

    fn encoded(event: &BrokerEvent) -> Value {
        Value::from(serde_json::to_string(event).expect("event must serialize"))
    }

    #[test]
    fn events_channel_round_trips_to_its_session_id() {
        let session = Uuid::new_v4();
        let chan = events_chan(session);
        assert!(chan.starts_with(ROOM_CHANNEL_PREFIX));
        assert!(chan.ends_with(ROOM_CHANNEL_SUFFIX));
        assert_eq!(session_from_events_chan(&chan), Some(session));
    }

    #[test]
    fn events_pattern_matches_every_room_channel() {
        // The one glob the shared subscriber registers has to cover exactly
        // what `publish` writes to, or the whole product goes silent.
        let (prefix, suffix) = ROOM_EVENTS_PATTERN
            .split_once('*')
            .expect("pattern must contain a wildcard");
        let chan = events_chan(Uuid::new_v4());
        assert!(chan.starts_with(prefix), "{chan} must start with {prefix}");
        assert!(chan.ends_with(suffix), "{chan} must end with {suffix}");
    }

    #[test]
    fn foreign_channels_are_not_mistaken_for_room_events() {
        // The glob's `*` spans `:` too, so the pump has to reject anything it
        // cannot turn back into a session id.
        assert_eq!(
            session_from_events_chan("aulalite:room:not-a-uuid:events"),
            None
        );
        assert_eq!(session_from_events_chan("aulalite:room::events"), None);
        assert_eq!(
            session_from_events_chan(&presence_key(Uuid::new_v4())),
            None
        );
        let session = Uuid::new_v4();
        assert_eq!(
            session_from_events_chan(&format!("other:room:{}:events", simple(session))),
            None
        );
    }

    #[test]
    fn fanout_delivers_only_to_the_target_room() {
        let fanout = Arc::new(RoomFanout::default());
        let room_a = Uuid::new_v4();
        let room_b = Uuid::new_v4();
        let (mut rx_a, _reg_a) = RoomFanout::register(&fanout, room_a);
        let (mut rx_b, _reg_b) = RoomFanout::register(&fanout, room_b);

        assert_eq!(
            fanout.deliver(room_a, &BrokerEvent::PresenceCount { count: 7 }),
            1
        );

        match rx_a.try_recv() {
            Ok(BrokerEvent::PresenceCount { count }) => assert_eq!(count, 7),
            unexpected => panic!("room A socket missed its event: {unexpected:?}"),
        }
        assert!(
            rx_b.try_recv().is_err(),
            "a socket in room B must never see room A's event"
        );
    }

    #[test]
    fn fanout_reaches_every_socket_in_the_room() {
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (mut first, _first_reg) = RoomFanout::register(&fanout, room);
        let (mut second, _second_reg) = RoomFanout::register(&fanout, room);
        assert_eq!(fanout.socket_count(room), 2);

        assert_eq!(fanout.deliver(room, &BrokerEvent::SessionEnded), 2);
        assert!(matches!(first.try_recv(), Ok(BrokerEvent::SessionEnded)));
        assert!(matches!(second.try_recv(), Ok(BrokerEvent::SessionEnded)));
    }

    #[test]
    fn last_socket_to_leave_drops_the_room_entry() {
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (mut rx_first, first) = RoomFanout::register(&fanout, room);
        let (mut rx_second, second) = RoomFanout::register(&fanout, room);
        assert_eq!(fanout.room_count(), 1);

        drop(first);
        assert_eq!(fanout.socket_count(room), 1, "only the leaver is removed");
        assert_eq!(fanout.room_count(), 1);

        drop(second);
        assert_eq!(fanout.socket_count(room), 0);
        assert_eq!(
            fanout.room_count(),
            0,
            "an emptied room must not linger in the registry"
        );

        // The receivers outlive their registrations; delivery is now a no-op.
        assert_eq!(fanout.deliver(room, &BrokerEvent::SessionEnded), 0);
        assert!(rx_first.try_recv().is_err());
        assert!(rx_second.try_recv().is_err());
    }

    #[test]
    fn dropping_one_room_leaves_the_others_registered() {
        let fanout = Arc::new(RoomFanout::default());
        let room_a = Uuid::new_v4();
        let room_b = Uuid::new_v4();
        let (_rx_a, reg_a) = RoomFanout::register(&fanout, room_a);
        let (mut rx_b, _reg_b) = RoomFanout::register(&fanout, room_b);
        assert_eq!(fanout.room_count(), 2);

        drop(reg_a);
        assert_eq!(fanout.room_count(), 1);
        assert_eq!(fanout.socket_count(room_a), 0);
        assert_eq!(fanout.deliver(room_b, &BrokerEvent::SessionEnded), 1);
        assert!(matches!(rx_b.try_recv(), Ok(BrokerEvent::SessionEnded)));
    }

    #[test]
    fn closed_sockets_are_pruned_on_delivery() {
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (rx, registration) = RoomFanout::register(&fanout, room);
        // The WebSocket task went away before its registration ran.
        drop(rx);

        assert_eq!(fanout.deliver(room, &BrokerEvent::SessionEnded), 0);
        assert_eq!(fanout.room_count(), 0);

        // The late drop must neither panic nor resurrect the room entry.
        drop(registration);
        assert_eq!(fanout.room_count(), 0);
    }

    #[test]
    fn a_backed_up_socket_loses_events_but_keeps_its_slot() {
        // One stuck socket must not be able to stall the single shared pump,
        // and must not be evicted either — it may still drain.
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (mut slow, _slow_reg) = RoomFanout::register(&fanout, room);
        for _ in 0..SOCKET_CHANNEL_CAPACITY {
            assert_eq!(fanout.deliver(room, &BrokerEvent::SessionEnded), 1);
        }

        assert_eq!(fanout.deliver(room, &BrokerEvent::SessionEnded), 0);
        assert_eq!(fanout.socket_count(room), 1);
        assert!(matches!(slow.try_recv(), Ok(BrokerEvent::SessionEnded)));
    }

    #[test]
    fn dispatch_routes_a_published_payload_to_its_room_only() {
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let bystander = Uuid::new_v4();
        let (mut rx, _reg) = RoomFanout::register(&fanout, room);
        let (mut bystander_rx, _bystander_reg) = RoomFanout::register(&fanout, bystander);

        let payload = encoded(&BrokerEvent::PresenceCount { count: 3 });
        assert_eq!(dispatch_event(&fanout, &events_chan(room), payload), 1);

        match rx.try_recv() {
            Ok(BrokerEvent::PresenceCount { count }) => assert_eq!(count, 3),
            unexpected => panic!("expected the presence count: {unexpected:?}"),
        }
        assert!(
            bystander_rx.try_recv().is_err(),
            "another room's socket must stay untouched"
        );
    }

    #[test]
    fn dispatch_ignores_unknown_channels_and_undecodable_payloads() {
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (mut rx, _reg) = RoomFanout::register(&fanout, room);

        // Right room, body that is not a `BrokerEvent`.
        assert_eq!(
            dispatch_event(
                &fanout,
                &events_chan(room),
                Value::from("not json".to_string())
            ),
            0
        );
        // Well-formed body on a channel that is not a room events channel.
        assert_eq!(
            dispatch_event(
                &fanout,
                "aulalite:room:not-a-uuid:events",
                encoded(&BrokerEvent::SessionEnded)
            ),
            0
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn dispatch_for_a_room_with_no_local_socket_is_a_no_op() {
        // Every replica sees every room's traffic under the shared pattern;
        // rooms nobody here is in must cost nothing and leave no entry behind.
        let fanout = Arc::new(RoomFanout::default());
        assert_eq!(
            dispatch_event(
                &fanout,
                &events_chan(Uuid::new_v4()),
                encoded(&BrokerEvent::SessionEnded)
            ),
            0
        );
        assert_eq!(fanout.room_count(), 0);
    }

    #[test]
    fn dropping_the_subscription_deregisters_the_socket() {
        // The wiring `subscribe` actually returns: the teardown handle rides
        // along inside the `BrokerSubscription` the socket task owns.
        let fanout = Arc::new(RoomFanout::default());
        let room = Uuid::new_v4();
        let (rx, registration) = RoomFanout::register(&fanout, room);
        let subscription = BrokerSubscription::with_teardown(rx, Box::new(registration));
        assert_eq!(fanout.socket_count(room), 1);

        drop(subscription);
        assert_eq!(fanout.room_count(), 0);
    }
}
