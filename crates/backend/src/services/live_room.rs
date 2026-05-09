// crates/backend/src/services/live_room.rs
//! Live-room real-time primitives: broker types, wildcard path matcher,
//! token-bucket rate limiter. Pure helpers in this file; trait + Mock in
//! Task 4; Redis impl in Task 5.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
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
    ChatDeleted { id: Uuid },
    HandRaiseChanged {
        user_id: Uuid,
        raised: bool,
        queue_position: Option<u32>,
    },
    PresenceCount { count: u32 },
    PresenceList { participants: Vec<PresenceEntry> },
    Promoted {
        user_id: Uuid,
        publish_url: String,
        publish_password: String,
    },
    Demoted { user_id: Uuid },
    StudentPublishing { user_id: Uuid, path: String },
    Kicked { user_id: Uuid },
    SessionEnded,
    RateLimited { retry_after_ms: u64 },
    Error { code: String, message: String },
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
        Self { capacity, tokens: capacity, refill_period, last_refill: Instant::now() }
    }

    /// Returns Ok if a token was consumed, Err(retry_after) if not.
    pub fn try_consume(&mut self) -> Result<(), Duration> {
        self.refill_now();
        if self.tokens > 0 {
            self.tokens -= 1;
            Ok(())
        } else {
            Err(self.refill_period.saturating_sub(self.last_refill.elapsed()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matches_single_segment() {
        assert!(matches_wildcard_path("aula/x/y/z/student/*", "aula/x/y/z/student/abc"));
        assert!(matches_wildcard_path("aula/x/y/z/student/*", "aula/x/y/z/student/123"));
    }

    #[test]
    fn wildcard_rejects_multi_segment() {
        assert!(!matches_wildcard_path("aula/x/y/z/student/*", "aula/x/y/z/student/abc/screen"));
    }

    #[test]
    fn wildcard_rejects_wrong_prefix() {
        assert!(!matches_wildcard_path("aula/x/y/z/student/*", "aula/X/y/z/student/abc"));
    }

    #[test]
    fn wildcard_rejects_empty_segment() {
        assert!(!matches_wildcard_path("aula/x/y/z/student/*", "aula/x/y/z/student/"));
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
            BrokerEvent::Chat { body, sender_display_name, .. } => {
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
}
