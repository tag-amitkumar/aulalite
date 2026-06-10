// crates/backend/src/services/live_room.rs
//! Live-room real-time primitives: broker types, wildcard path matcher,
//! token-bucket rate limiter. Pure helpers in this file; trait + Mock in
//! Task 4; Redis impl in Task 5.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct PresenceEntry {
    pub user_id: Uuid,
    pub display_name: String,
    pub role: String,
    pub last_seen_ms: i64,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct HandRaiseEntry {
    pub user_id: Uuid,
    pub display_name: String,
    pub raised_at_ms: i64,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WhiteboardTool {
    Pen,
    Eraser,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct WhiteboardPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct WhiteboardStroke {
    pub id: String,
    pub points: Vec<WhiteboardPoint>,
    pub color: String,
    pub width: f32,
    pub tool: WhiteboardTool,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrokerEvent {
    Chat {
        id: Uuid,
        sender_user_id: Uuid,
        sender_display_name: String,
        body: String,
        created_at: chrono::DateTime<chrono::Utc>,
    },
    ChatDeleted {
        id: Uuid,
    },
    HandRaiseChanged {
        user_id: Uuid,
        raised: bool,
        #[serde(default)]
        display_name: String,
        queue_position: Option<u32>,
    },
    PresenceCount {
        count: u32,
    },
    PresenceList {
        participants: Vec<PresenceEntry>,
    },
    Promoted {
        user_id: Uuid,
        publish_url: String,
        publish_password: String,
    },
    Demoted {
        user_id: Uuid,
        #[serde(default)]
        display_name: String,
    },
    StudentPublishing {
        user_id: Uuid,
        path: String,
        #[serde(default)]
        display_name: String,
    },
    WhiteboardStroke {
        stroke: WhiteboardStroke,
    },
    /// Full board state, sent point-to-point to a socket right after it
    /// subscribes so late joiners and reconnects see existing strokes.
    WhiteboardSnapshot {
        strokes: Vec<WhiteboardStroke>,
    },
    /// A single stroke was removed (teacher undo).
    WhiteboardStrokeRemoved {
        stroke_id: String,
    },
    WhiteboardClear,
    Kicked {
        user_id: Uuid,
    },
    SessionEnded,
    RateLimited {
        retry_after_ms: u64,
    },
    Error {
        code: String,
        message: String,
    },
    /// A client-issued command failed server-side. The client should surface
    /// `reason` (already user-facing) and not retry automatically.
    CommandFailed {
        command: String,
        reason: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    #[error("broker transport: {0}")]
    Transport(String),
    #[error("broker payload: {0}")]
    Payload(String),
}

/// Returns `true` if `requested_path` matches `claim_path`. Supports a
/// trailing `/*` single-segment wildcard.
pub fn matches_wildcard_path(claim_path: &str, requested_path: &str) -> bool {
    if let Some(prefix) = claim_path.strip_suffix("/*") {
        if let Some(remainder) = requested_path.strip_prefix(prefix) {
            if let Some(seg) = remainder.strip_prefix('/') {
                return !seg.is_empty() && !seg.contains('/');
            }
        }
        false
    } else {
        claim_path == requested_path
    }
}

pub fn validate_whiteboard_stroke(stroke: &WhiteboardStroke) -> Result<(), &'static str> {
    if stroke.id.trim().is_empty() || stroke.id.len() > 96 {
        return Err("stroke id is invalid");
    }
    if stroke.points.len() < 2 {
        return Err("stroke must contain at least two points");
    }
    if stroke.points.len() > 512 {
        return Err("stroke contains too many points");
    }
    let color = stroke.color.as_bytes();
    let hex = color.strip_prefix(b"#").unwrap_or_default();
    if !matches!(hex.len(), 3 | 6 | 8) || !hex.iter().all(u8::is_ascii_hexdigit) {
        return Err("stroke color is invalid");
    }
    if !stroke.width.is_finite() || stroke.width < 1.0 || stroke.width > 32.0 {
        return Err("stroke width is invalid");
    }
    for p in &stroke.points {
        if !p.x.is_finite() || !p.y.is_finite() {
            return Err("stroke point is invalid");
        }
        if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
            return Err("stroke point is outside the board");
        }
    }
    Ok(())
}

/// In-memory token bucket. Per-(connection, action) instances live in the
/// WebSocket task. Tests construct directly.
pub struct TokenBucket {
    capacity: u32,
    tokens: u32,
    refill_period: Duration,
    last_refill: Instant,
}

impl TokenBucket {
    pub fn new(capacity: u32, refill_period: Duration) -> Self {
        Self {
            capacity,
            tokens: capacity,
            refill_period,
            last_refill: Instant::now(),
        }
    }

    /// Returns Ok if a token was consumed, Err(retry_after) if not.
    pub fn try_consume(&mut self) -> Result<(), Duration> {
        self.refill_now();
        if self.tokens > 0 {
            self.tokens -= 1;
            Ok(())
        } else {
            Err(self
                .refill_period
                .saturating_sub(self.last_refill.elapsed()))
        }
    }

    fn refill_now(&mut self) {
        let elapsed = self.last_refill.elapsed();
        if elapsed >= self.refill_period {
            let n = (elapsed.as_nanos() / self.refill_period.as_nanos()) as u32;
            self.tokens = self.tokens.saturating_add(n).min(self.capacity);
            self.last_refill = Instant::now();
        }
    }
}

#[async_trait]
pub trait LiveRoomBroker: Send + Sync {
    async fn publish(&self, session_id: Uuid, event: BrokerEvent) -> Result<(), BrokerError>;
    async fn subscribe(&self, session_id: Uuid) -> Result<BrokerSubscription, BrokerError>;
    async fn presence_join(
        &self,
        session_id: Uuid,
        entry: PresenceEntry,
    ) -> Result<(), BrokerError>;
    async fn presence_heartbeat(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError>;
    async fn presence_leave(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError>;
    async fn presence_count(&self, session_id: Uuid) -> Result<u32, BrokerError>;
    async fn presence_list(&self, session_id: Uuid) -> Result<Vec<PresenceEntry>, BrokerError>;
    async fn presence_evict_stale(
        &self,
        session_id: Uuid,
        older_than_ms: i64,
    ) -> Result<u32, BrokerError>;
    async fn hand_raise(&self, session_id: Uuid, user_id: Uuid) -> Result<u32, BrokerError>;
    async fn hand_lower(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError>;
    async fn hand_queue(&self, session_id: Uuid) -> Result<Vec<HandRaiseEntry>, BrokerError>;
    async fn kick_set(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        ttl: Duration,
    ) -> Result<(), BrokerError>;
    async fn is_kicked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, BrokerError>;
    /// Append a validated stroke to the session's board history (capped at
    /// `MAX_WHITEBOARD_STROKES`; older strokes are dropped first).
    async fn whiteboard_append(
        &self,
        session_id: Uuid,
        stroke: WhiteboardStroke,
    ) -> Result<(), BrokerError>;
    /// Remove the most recent stroke (teacher undo). Returns its id, or
    /// `None` when the board is empty.
    async fn whiteboard_remove_last(&self, session_id: Uuid)
        -> Result<Option<String>, BrokerError>;
    /// The current board history, oldest stroke first.
    async fn whiteboard_strokes(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<WhiteboardStroke>, BrokerError>;
    /// Drop the board history (teacher clear).
    async fn whiteboard_clear(&self, session_id: Uuid) -> Result<(), BrokerError>;
    /// Drop all per-room state (board history, presence, hand queue) once a
    /// session ends so nothing lingers in the broker store.
    async fn clear_room_state(&self, session_id: Uuid) -> Result<(), BrokerError>;
}

/// Board history cap, matching the frontend `MAX_STROKES`.
pub const MAX_WHITEBOARD_STROKES: usize = 256;

pub struct BrokerSubscription {
    pub rx: mpsc::Receiver<BrokerEvent>,
}

impl BrokerSubscription {
    pub async fn recv(&mut self) -> Option<BrokerEvent> {
        self.rx.recv().await
    }
}

#[derive(Clone, Default)]
pub struct MockLiveRoomBroker {
    inner: Arc<Mutex<MockBrokerInner>>,
}

#[derive(Default)]
struct MockBrokerInner {
    subs: HashMap<Uuid, Vec<mpsc::Sender<BrokerEvent>>>,
    presence: HashMap<Uuid, HashMap<Uuid, PresenceEntry>>,
    queue: HashMap<Uuid, VecDeque<HandRaiseEntry>>,
    kicks: HashMap<Uuid, HashSet<Uuid>>,
    whiteboard: HashMap<Uuid, Vec<WhiteboardStroke>>,
}

impl MockLiveRoomBroker {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl LiveRoomBroker for MockLiveRoomBroker {
    async fn publish(&self, session_id: Uuid, event: BrokerEvent) -> Result<(), BrokerError> {
        let senders = {
            let g = self.inner.lock().unwrap();
            g.subs.get(&session_id).cloned().unwrap_or_default()
        };
        for s in senders {
            let _ = s.send(event.clone()).await;
        }
        Ok(())
    }

    async fn subscribe(&self, session_id: Uuid) -> Result<BrokerSubscription, BrokerError> {
        let (tx, rx) = mpsc::channel(64);
        self.inner
            .lock()
            .unwrap()
            .subs
            .entry(session_id)
            .or_default()
            .push(tx);
        Ok(BrokerSubscription { rx })
    }

    async fn presence_join(
        &self,
        session_id: Uuid,
        entry: PresenceEntry,
    ) -> Result<(), BrokerError> {
        self.inner
            .lock()
            .unwrap()
            .presence
            .entry(session_id)
            .or_default()
            .insert(entry.user_id, entry);
        Ok(())
    }

    async fn presence_heartbeat(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        let mut g = self.inner.lock().unwrap();
        if let Some(map) = g.presence.get_mut(&session_id) {
            if let Some(entry) = map.get_mut(&user_id) {
                entry.last_seen_ms = chrono::Utc::now().timestamp_millis();
            }
        }
        Ok(())
    }

    async fn presence_leave(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        if let Some(map) = self.inner.lock().unwrap().presence.get_mut(&session_id) {
            map.remove(&user_id);
        }
        Ok(())
    }

    async fn presence_count(&self, session_id: Uuid) -> Result<u32, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .presence
            .get(&session_id)
            .map(|m| m.len() as u32)
            .unwrap_or(0))
    }

    async fn presence_list(&self, session_id: Uuid) -> Result<Vec<PresenceEntry>, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .presence
            .get(&session_id)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default())
    }

    async fn presence_evict_stale(
        &self,
        session_id: Uuid,
        older_than_ms: i64,
    ) -> Result<u32, BrokerError> {
        let mut count = 0u32;
        if let Some(map) = self.inner.lock().unwrap().presence.get_mut(&session_id) {
            let stale: Vec<Uuid> = map
                .iter()
                .filter(|(_, e)| e.last_seen_ms < older_than_ms)
                .map(|(k, _)| *k)
                .collect();
            for k in stale {
                map.remove(&k);
                count += 1;
            }
        }
        Ok(count)
    }

    async fn hand_raise(&self, session_id: Uuid, user_id: Uuid) -> Result<u32, BrokerError> {
        let mut g = self.inner.lock().unwrap();
        let q = g.queue.entry(session_id).or_default();
        if !q.iter().any(|e| e.user_id == user_id) {
            q.push_back(HandRaiseEntry {
                user_id,
                display_name: String::new(),
                raised_at_ms: chrono::Utc::now().timestamp_millis(),
            });
        }
        Ok(q.len() as u32)
    }

    async fn hand_lower(&self, session_id: Uuid, user_id: Uuid) -> Result<(), BrokerError> {
        if let Some(q) = self.inner.lock().unwrap().queue.get_mut(&session_id) {
            q.retain(|e| e.user_id != user_id);
        }
        Ok(())
    }

    async fn hand_queue(&self, session_id: Uuid) -> Result<Vec<HandRaiseEntry>, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .queue
            .get(&session_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default())
    }

    async fn kick_set(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        _ttl: Duration,
    ) -> Result<(), BrokerError> {
        self.inner
            .lock()
            .unwrap()
            .kicks
            .entry(session_id)
            .or_default()
            .insert(user_id);
        Ok(())
    }

    async fn is_kicked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .kicks
            .get(&session_id)
            .is_some_and(|s| s.contains(&user_id)))
    }

    async fn whiteboard_append(
        &self,
        session_id: Uuid,
        stroke: WhiteboardStroke,
    ) -> Result<(), BrokerError> {
        let mut g = self.inner.lock().unwrap();
        let board = g.whiteboard.entry(session_id).or_default();
        board.push(stroke);
        let len = board.len();
        if len > MAX_WHITEBOARD_STROKES {
            board.drain(..len - MAX_WHITEBOARD_STROKES);
        }
        Ok(())
    }

    async fn whiteboard_remove_last(
        &self,
        session_id: Uuid,
    ) -> Result<Option<String>, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .whiteboard
            .get_mut(&session_id)
            .and_then(|b| b.pop())
            .map(|s| s.id))
    }

    async fn whiteboard_strokes(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<WhiteboardStroke>, BrokerError> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .whiteboard
            .get(&session_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn whiteboard_clear(&self, session_id: Uuid) -> Result<(), BrokerError> {
        self.inner.lock().unwrap().whiteboard.remove(&session_id);
        Ok(())
    }

    async fn clear_room_state(&self, session_id: Uuid) -> Result<(), BrokerError> {
        let mut g = self.inner.lock().unwrap();
        g.whiteboard.remove(&session_id);
        g.presence.remove(&session_id);
        g.queue.remove(&session_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(id: &str) -> WhiteboardStroke {
        WhiteboardStroke {
            id: id.to_string(),
            points: vec![
                WhiteboardPoint { x: 0.1, y: 0.1 },
                WhiteboardPoint { x: 0.2, y: 0.2 },
            ],
            color: "#111827".into(),
            width: 4.0,
            tool: WhiteboardTool::Pen,
        }
    }

    #[tokio::test]
    async fn mock_broker_whiteboard_history_appends_caps_and_removes() {
        let broker = MockLiveRoomBroker::new();
        let session = Uuid::new_v4();

        // Appends keep insertion order and cap at MAX_WHITEBOARD_STROKES
        // (oldest dropped first).
        for i in 0..MAX_WHITEBOARD_STROKES + 5 {
            broker
                .whiteboard_append(session, stroke(&format!("s{i}")))
                .await
                .unwrap();
        }
        let strokes = broker.whiteboard_strokes(session).await.unwrap();
        assert_eq!(strokes.len(), MAX_WHITEBOARD_STROKES);
        assert_eq!(strokes.first().unwrap().id, "s5");

        // Undo pops the most recent stroke and returns its id.
        let removed = broker.whiteboard_remove_last(session).await.unwrap();
        assert_eq!(removed.as_deref(), Some("s260"));

        // Clear empties the board; remove on empty returns None.
        broker.whiteboard_clear(session).await.unwrap();
        assert!(broker.whiteboard_strokes(session).await.unwrap().is_empty());
        assert_eq!(broker.whiteboard_remove_last(session).await.unwrap(), None);
    }

    #[tokio::test]
    async fn mock_broker_clear_room_state_drops_all_room_keys() {
        let broker = MockLiveRoomBroker::new();
        let session = Uuid::new_v4();
        let user = Uuid::new_v4();
        broker.whiteboard_append(session, stroke("a")).await.unwrap();
        broker
            .presence_join(
                session,
                PresenceEntry {
                    user_id: user,
                    display_name: "T".into(),
                    role: "teacher".into(),
                    last_seen_ms: 0,
                },
            )
            .await
            .unwrap();
        broker.hand_raise(session, user).await.unwrap();

        broker.clear_room_state(session).await.unwrap();

        assert!(broker.whiteboard_strokes(session).await.unwrap().is_empty());
        assert_eq!(broker.presence_count(session).await.unwrap(), 0);
        assert!(broker.hand_queue(session).await.unwrap().is_empty());
    }

    #[test]
    fn wildcard_matches_single_segment() {
        assert!(matches_wildcard_path(
            "aula/x/y/z/student/*",
            "aula/x/y/z/student/abc"
        ));
        assert!(matches_wildcard_path(
            "aula/x/y/z/student/*",
            "aula/x/y/z/student/123"
        ));
    }

    #[test]
    fn wildcard_rejects_multi_segment() {
        assert!(!matches_wildcard_path(
            "aula/x/y/z/student/*",
            "aula/x/y/z/student/abc/screen"
        ));
    }

    #[test]
    fn wildcard_rejects_wrong_prefix() {
        assert!(!matches_wildcard_path(
            "aula/x/y/z/student/*",
            "aula/X/y/z/student/abc"
        ));
    }

    #[test]
    fn wildcard_rejects_empty_segment() {
        assert!(!matches_wildcard_path(
            "aula/x/y/z/student/*",
            "aula/x/y/z/student/"
        ));
    }

    #[test]
    fn exact_match_without_wildcard() {
        assert!(matches_wildcard_path("aula/x/y/z", "aula/x/y/z"));
        assert!(!matches_wildcard_path("aula/x/y/z", "aula/x/y/z/extra"));
    }

    #[test]
    fn token_bucket_initial_full_capacity() {
        let mut tb = TokenBucket::new(3, Duration::from_secs(60));
        assert!(tb.try_consume().is_ok());
        assert!(tb.try_consume().is_ok());
        assert!(tb.try_consume().is_ok());
    }

    #[test]
    fn token_bucket_drains_then_blocks() {
        let mut tb = TokenBucket::new(1, Duration::from_secs(60));
        assert!(tb.try_consume().is_ok());
        assert!(tb.try_consume().is_err());
    }

    #[test]
    fn token_bucket_refills_after_period() {
        let mut tb = TokenBucket::new(1, Duration::from_millis(50));
        assert!(tb.try_consume().is_ok());
        assert!(tb.try_consume().is_err());
        std::thread::sleep(Duration::from_millis(60));
        assert!(tb.try_consume().is_ok());
    }

    #[test]
    fn broker_event_chat_round_trips_json() {
        let evt = BrokerEvent::Chat {
            id: Uuid::nil(),
            sender_user_id: Uuid::nil(),
            sender_display_name: "Alice".into(),
            body: "hello".into(),
            created_at: chrono::Utc::now(),
        };
        let s = serde_json::to_string(&evt).unwrap();
        let d: BrokerEvent = serde_json::from_str(&s).unwrap();
        match d {
            BrokerEvent::Chat {
                body,
                sender_display_name,
                ..
            } => {
                assert_eq!(body, "hello");
                assert_eq!(sender_display_name, "Alice");
            }
            _ => panic!("wrong variant after round-trip"),
        }
    }

    #[test]
    fn broker_event_session_ended_round_trips_json() {
        let evt = BrokerEvent::SessionEnded;
        let s = serde_json::to_string(&evt).unwrap();
        let d: BrokerEvent = serde_json::from_str(&s).unwrap();
        assert!(matches!(d, BrokerEvent::SessionEnded));
    }

    #[tokio::test]
    async fn mock_broker_publish_received_by_subscriber() {
        let session_id = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        let mut sub = broker.subscribe(session_id).await.unwrap();
        broker
            .publish(session_id, BrokerEvent::SessionEnded)
            .await
            .unwrap();
        let evt = sub.recv().await.unwrap();
        assert!(matches!(evt, BrokerEvent::SessionEnded));
    }

    #[tokio::test]
    async fn mock_broker_isolated_per_session() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        let mut sub = broker.subscribe(s1).await.unwrap();
        broker.publish(s2, BrokerEvent::SessionEnded).await.unwrap();
        let timeout = tokio::time::timeout(Duration::from_millis(100), sub.recv()).await;
        assert!(
            timeout.is_err(),
            "subscriber on s1 must not receive s2's events"
        );
    }

    #[tokio::test]
    async fn mock_broker_presence_join_increments_count() {
        let session_id = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        broker
            .presence_join(
                session_id,
                PresenceEntry {
                    user_id: Uuid::new_v4(),
                    display_name: "A".into(),
                    role: "student".into(),
                    last_seen_ms: 0,
                },
            )
            .await
            .unwrap();
        assert_eq!(broker.presence_count(session_id).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn mock_broker_presence_evict_stale() {
        let session_id = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        broker
            .presence_join(
                session_id,
                PresenceEntry {
                    user_id: Uuid::new_v4(),
                    display_name: "old".into(),
                    role: "student".into(),
                    last_seen_ms: 1_000,
                },
            )
            .await
            .unwrap();
        broker
            .presence_join(
                session_id,
                PresenceEntry {
                    user_id: Uuid::new_v4(),
                    display_name: "fresh".into(),
                    role: "student".into(),
                    last_seen_ms: 9_999_999_999_999,
                },
            )
            .await
            .unwrap();
        let evicted = broker
            .presence_evict_stale(session_id, 5_000_000_000)
            .await
            .unwrap();
        assert_eq!(evicted, 1);
        assert_eq!(broker.presence_count(session_id).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn mock_broker_hand_raise_appends_and_returns_position() {
        let session_id = Uuid::new_v4();
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        let p1 = broker.hand_raise(session_id, u1).await.unwrap();
        let p2 = broker.hand_raise(session_id, u2).await.unwrap();
        assert_eq!(p1, 1);
        assert_eq!(p2, 2);
    }

    #[tokio::test]
    async fn mock_broker_kick_then_is_kicked() {
        let session_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let broker = MockLiveRoomBroker::new();
        assert!(!broker.is_kicked(session_id, user_id).await.unwrap());
        broker
            .kick_set(session_id, user_id, Duration::from_secs(3600))
            .await
            .unwrap();
        assert!(broker.is_kicked(session_id, user_id).await.unwrap());
    }

    fn sample_stroke() -> WhiteboardStroke {
        WhiteboardStroke {
            id: "stroke-1".into(),
            points: vec![
                WhiteboardPoint { x: 0.1, y: 0.2 },
                WhiteboardPoint { x: 0.3, y: 0.4 },
            ],
            color: "#111827".into(),
            width: 4.0,
            tool: WhiteboardTool::Pen,
        }
    }

    #[test]
    fn broker_event_whiteboard_stroke_round_trips_json() {
        let evt = BrokerEvent::WhiteboardStroke {
            stroke: sample_stroke(),
        };
        let s = serde_json::to_string(&evt).unwrap();
        assert!(s.contains("\"type\":\"whiteboard_stroke\""));
        let d: BrokerEvent = serde_json::from_str(&s).unwrap();
        match d {
            BrokerEvent::WhiteboardStroke { stroke } => {
                assert_eq!(stroke.id, "stroke-1");
                assert_eq!(stroke.points.len(), 2);
            }
            other => panic!("wrong event: {other:?}"),
        }
    }

    #[test]
    fn broker_event_whiteboard_clear_round_trips_json() {
        let evt = BrokerEvent::WhiteboardClear;
        let s = serde_json::to_string(&evt).unwrap();
        assert_eq!(s, "{\"type\":\"whiteboard_clear\"}");
        let d: BrokerEvent = serde_json::from_str(&s).unwrap();
        assert!(matches!(d, BrokerEvent::WhiteboardClear));
    }

    #[test]
    fn validate_whiteboard_stroke_accepts_normal_stroke() {
        assert_eq!(validate_whiteboard_stroke(&sample_stroke()), Ok(()));
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_oversized_points() {
        let mut stroke = sample_stroke();
        stroke.points = (0..513)
            .map(|i| WhiteboardPoint {
                x: (i as f32 % 100.0) / 100.0,
                y: 0.5,
            })
            .collect();
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke contains too many points")
        );
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_empty_id() {
        let mut stroke = sample_stroke();
        stroke.id = "   ".into();
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke id is invalid")
        );
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_too_few_points() {
        let mut stroke = sample_stroke();
        stroke.points = vec![WhiteboardPoint { x: 0.1, y: 0.2 }];
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke must contain at least two points")
        );
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_non_hex_color() {
        let mut stroke = sample_stroke();
        stroke.color = "#zzzzzz".into();
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke color is invalid")
        );
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_invalid_width() {
        let mut stroke = sample_stroke();
        stroke.width = 0.5;
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke width is invalid")
        );
    }

    #[test]
    fn validate_whiteboard_stroke_rejects_out_of_range_point() {
        let mut stroke = sample_stroke();
        stroke.points[0].x = 1.1;
        assert_eq!(
            validate_whiteboard_stroke(&stroke),
            Err("stroke point is outside the board")
        );
    }
}
