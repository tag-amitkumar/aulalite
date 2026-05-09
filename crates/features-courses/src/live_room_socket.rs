// crates/features-courses/src/live_room_socket.rs
//! WebSocket client for the live room. Pure helpers in this file are
//! cross-platform and unit-tested; the wasm32 connection driver is gated.

use serde::Deserialize;

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Chat {
        id: String,
        sender_user_id: String,
        sender_display_name: String,
        body: String,
        created_at: String,
    },
    ChatDeleted { id: String },
    HandRaiseChanged {
        user_id: String,
        raised: bool,
        queue_position: Option<u32>,
    },
    PresenceCount { count: u32 },
    PresenceList { participants: Vec<PresenceParticipant> },
    Promoted {
        user_id: String,
        publish_url: String,
        publish_password: String,
    },
    Demoted { user_id: String },
    StudentPublishing { user_id: String, path: String },
    Kicked { user_id: String },
    SessionEnded,
    RateLimited { retry_after_ms: u64 },
    Error { code: String, message: String },
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct PresenceParticipant {
    pub user_id: String,
    pub display_name: String,
    pub role: String,
}

pub fn parse_event(text: &str) -> Result<ServerEvent, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// Returns the next backoff delay (in ms) given the attempt count.
/// Sequence: 1000, 2000, 4000, 8000, 30000, 30000, ...
pub fn backoff_delay_ms(attempt: u32) -> u64 {
    match attempt {
        0 => 1000,
        1 => 2000,
        2 => 4000,
        3 => 8000,
        _ => 30000,
    }
}

#[cfg(target_arch = "wasm32")]
pub fn build_ws_url(api_origin: &str, session_id: &str) -> String {
    let scheme = if api_origin.starts_with("https") { "wss" } else { "ws" };
    let host = api_origin.trim_start_matches("http://").trim_start_matches("https://");
    format!("{scheme}://{host}/v1/sessions/{session_id}/socket")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn build_ws_url(_api_origin: &str, _session_id: &str) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chat_event() {
        let raw = r#"{"type":"chat","id":"00000000-0000-0000-0000-000000000000","sender_user_id":"00000000-0000-0000-0000-000000000000","sender_display_name":"A","body":"hi","created_at":"2026-05-09T12:00:00Z"}"#;
        match parse_event(raw).unwrap() {
            ServerEvent::Chat { body, sender_display_name, .. } => {
                assert_eq!(body, "hi");
                assert_eq!(sender_display_name, "A");
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn parses_session_ended() {
        match parse_event(r#"{"type":"session_ended"}"#).unwrap() {
            ServerEvent::SessionEnded => {}
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn parses_kicked() {
        match parse_event(r#"{"type":"kicked","user_id":"abc"}"#).unwrap() {
            ServerEvent::Kicked { user_id } => assert_eq!(user_id, "abc"),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_type() {
        assert!(parse_event(r#"{"type":"definitely_unknown"}"#).is_err());
    }

    #[test]
    fn backoff_sequence() {
        assert_eq!(backoff_delay_ms(0), 1000);
        assert_eq!(backoff_delay_ms(1), 2000);
        assert_eq!(backoff_delay_ms(2), 4000);
        assert_eq!(backoff_delay_ms(3), 8000);
        assert_eq!(backoff_delay_ms(4), 30000);
        assert_eq!(backoff_delay_ms(99), 30000);
    }
}

// wasm32 connection driver
#[cfg(target_arch = "wasm32")]
pub mod conn {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::{WebSocket, MessageEvent};

    pub struct LiveRoomSocket {
        ws: WebSocket,
    }

    impl LiveRoomSocket {
        pub fn connect(
            url: &str,
            mut on_event: impl FnMut(ServerEvent) + 'static,
        ) -> Result<Self, String> {
            let ws = WebSocket::new(url).map_err(|e| format!("ws new: {e:?}"))?;
            let cb = Closure::<dyn FnMut(MessageEvent)>::new(move |evt: MessageEvent| {
                if let Ok(s) = evt.data().dyn_into::<js_sys::JsString>() {
                    if let Some(rs) = s.as_string() {
                        if let Ok(parsed) = parse_event(&rs) {
                            on_event(parsed);
                        }
                    }
                }
            });
            ws.set_onmessage(Some(cb.as_ref().unchecked_ref()));
            cb.forget();
            Ok(Self { ws })
        }

        pub fn send_text(&self, text: &str) -> Result<(), String> {
            self.ws.send_with_str(text).map_err(|e| format!("ws send: {e:?}"))
        }

        pub fn close(&self) {
            let _ = self.ws.close();
        }
    }
}
