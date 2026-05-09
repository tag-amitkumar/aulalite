// crates/features-courses/src/live_room_broadcast.rs
//! Teacher publish UI. Web-only (wasm32). Native build renders a fallback.
//! Task 25: Adds chat / presence / hand-raise sidebars (is_teacher = true).
//! Task 4a: Persistent WebSocket connection + state hydration.

use design_system::{Button, ButtonVariant};
use dioxus::prelude::*;
use crate::live_room_shell::SessionStatus;
use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::live_room_hand_raise::{HandRaiseEntry, LiveRoomHandRaise};
use crate::live_room_presence::{LiveRoomPresence, PresenceParticipant};

// ---------------------------------------------------------------------------
// Broadcast publish state (unchanged)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum PublishState {
    Idle,
    GoingLive,
    Live { main_active: bool, screen_active: bool },
    Error(String),
}

// ---------------------------------------------------------------------------
// Sidebar state for the teacher view
// ---------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq)]
struct BroadcastSidebarState {
    messages: Vec<ChatMessage>,
    presence_count: u32,
    participants: Option<Vec<PresenceParticipant>>,
    queue: Vec<HandRaiseEntry>,
}

// ---------------------------------------------------------------------------
// Props
// ---------------------------------------------------------------------------

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomBroadcastProps {
    pub session_id: String,
    pub status: SessionStatus,
}

// ---------------------------------------------------------------------------
// Root component
// ---------------------------------------------------------------------------

pub fn LiveRoomBroadcast(props: LiveRoomBroadcastProps) -> Element {
    let mut state = use_signal(|| {
        if props.status == SessionStatus::Live {
            PublishState::Live { main_active: true, screen_active: false }
        } else {
            PublishState::Idle
        }
    });

    let sidebar_state = use_signal(BroadcastSidebarState::default);

    // wasm32: establish persistent WebSocket, hydrate sidebar state on events.
    #[cfg(target_arch = "wasm32")]
    let socket = use_persistent_socket_broadcast(props.session_id.clone(), sidebar_state);

    // Build sidebar action closures — teacher view, so is_teacher = true.
    let on_send = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |body: String| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "chat", "body": body}).to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = body;
        }
    };

    let on_delete = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |id: String| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "delete_message", "message_id": id})
                        .to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = id;
        }
    };

    // Teachers don't raise their own hand; on_raise is required by the prop but
    // the teacher branch of LiveRoomHandRaise never invokes it.
    let on_raise = move |_raise: bool| {};

    let on_accept = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |uid: String| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "accept_hand", "user_id": uid}).to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = uid;
        }
    };

    let on_demote = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |uid: String| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "demote_hand", "user_id": uid}).to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = uid;
        }
    };

    // on_kick closure — no broadcast UI button yet; closure exists for future use.
    #[allow(unused_variables)]
    let on_kick = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |uid: String| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "kick", "user_id": uid}).to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = uid;
        }
    };

    let session_id = props.session_id.clone();
    let on_go_live = {
        let session_id = session_id.clone();
        move |_| {
            state.set(PublishState::GoingLive);
            #[cfg(target_arch = "wasm32")]
            {
                let session_id = session_id.clone();
                let mut state_for_async = state;
                wasm_bindgen_futures::spawn_local(async move {
                    let result = go_live_flow(&session_id).await;
                    match result {
                        Ok(_) => state_for_async.set(PublishState::Live {
                            main_active: true, screen_active: false,
                        }),
                        Err(e) => state_for_async.set(PublishState::Error(e)),
                    }
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let _ = session_id.clone();
                state.set(PublishState::Error("publishing only available on web".into()));
            }
        }
    };

    let session_id_for_end = session_id.clone();
    let on_end = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let session_id = session_id_for_end.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = end_class_flow(&session_id).await;
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = session_id_for_end.clone();
        }
        state.set(PublishState::Idle);
    };

    let current = state.read().clone();
    rsx! {
        div { class: "live-room-broadcast",
            h2 { "Broadcast" }

            // Publish controls
            div { class: "live-room-broadcast-controls",
                match current {
                    PublishState::Idle => rsx! {
                        p { "Click 'Go Live' to start streaming." }
                        Button {
                            label: "Go Live".to_string(),
                            variant: ButtonVariant::Primary,
                            on_click: on_go_live,
                        }
                    },
                    PublishState::GoingLive => rsx! {
                        p { "Going live… requesting camera + mic permissions." }
                    },
                    PublishState::Live { main_active, screen_active } => rsx! {
                        div { class: "broadcast-status",
                            span { class: "live-pill", "● LIVE" }
                            if main_active { span { class: "track-active", "camera+mic" } }
                            if screen_active { span { class: "track-active", "screen" } }
                        }
                        p { "(Camera preview + screen-share toggle UI lands incrementally — for 1b-β minimum we render the live indicator and end-class control.)" }
                        Button {
                            label: "End Class".to_string(),
                            variant: ButtonVariant::Secondary,
                            on_click: on_end,
                        }
                    },
                    PublishState::Error(msg) => rsx! {
                        div { class: "form-error", "{msg}" }
                        Button {
                            label: "Try again".to_string(),
                            variant: ButtonVariant::Secondary,
                            on_click: move |_| state.set(PublishState::Idle),
                        }
                    },
                }
            }

            // Teacher sidebars — is_teacher = true
            div { class: "live-room-sidebars",
                LiveRoomChat {
                    messages: sidebar_state.read().messages.clone(),
                    is_teacher: true,
                    on_send: on_send,
                    on_delete: on_delete,
                }
                LiveRoomPresence {
                    count: sidebar_state.read().presence_count,
                    participants: sidebar_state.read().participants.clone(),
                    is_teacher: true,
                }
                LiveRoomHandRaise {
                    is_teacher: true,
                    my_hand_raised: false,
                    queue: sidebar_state.read().queue.clone(),
                    on_raise: on_raise,
                    on_accept: on_accept,
                    on_demote: on_demote,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Persistent socket — wasm32 only
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
fn use_persistent_socket_broadcast(
    session_id: String,
    sidebar_state: Signal<BroadcastSidebarState>,
) -> std::rc::Rc<std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>>
{
    use std::cell::RefCell;
    use std::rc::Rc;

    let socket: Rc<RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> =
        Rc::new(RefCell::new(None));

    let socket_for_effect = socket.clone();
    use_effect(move || {
        if socket_for_effect.borrow().is_some() {
            return;
        }
        if let Some(win) = web_sys::window() {
            let origin = win
                .location()
                .origin()
                .unwrap_or_else(|_| "http://localhost:8080".into());
            let url = crate::live_room_socket::build_ws_url(&origin, &session_id);
            let mut state_cb = sidebar_state;
            let socket_cb = socket_for_effect.clone();
            if let Ok(s) = crate::live_room_socket::conn::LiveRoomSocket::connect(
                &url,
                move |evt| {
                    let mut current = state_cb.write();
                    apply_event_to_broadcast_state(&mut current, evt, &socket_cb);
                },
            ) {
                *socket_for_effect.borrow_mut() = Some(s);
            }
        }
    });

    socket
}

// ---------------------------------------------------------------------------
// Event → broadcast sidebar state mutation — wasm32 only
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
fn apply_event_to_broadcast_state(
    state: &mut BroadcastSidebarState,
    evt: crate::live_room_socket::ServerEvent,
    _socket: &std::rc::Rc<
        std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>,
    >,
) {
    use crate::live_room_socket::ServerEvent;
    match evt {
        ServerEvent::Chat {
            id,
            sender_display_name,
            body,
            created_at,
            ..
        } => {
            state.messages.push(ChatMessage {
                id,
                sender_display_name,
                body,
                created_at,
                deleted: false,
            });
        }
        ServerEvent::ChatDeleted { id } => {
            for m in state.messages.iter_mut() {
                if m.id == id {
                    m.deleted = true;
                    m.body = "[deleted]".into();
                }
            }
        }
        ServerEvent::PresenceCount { count } => {
            state.presence_count = count;
        }
        ServerEvent::PresenceList { participants } => {
            state.participants = Some(
                participants
                    .into_iter()
                    .map(|p| PresenceParticipant {
                        user_id: p.user_id,
                        display_name: p.display_name,
                        role: p.role,
                    })
                    .collect(),
            );
        }
        ServerEvent::HandRaiseChanged {
            user_id,
            raised,
            queue_position,
        } => {
            // Teacher sees the queue; add/remove entries as students raise/lower.
            if raised && queue_position.is_some() {
                if !state.queue.iter().any(|e| e.user_id == user_id) {
                    let short: String = user_id.chars().take(8).collect();
                    state.queue.push(HandRaiseEntry {
                        user_id: user_id.clone(),
                        display_name: format!("user-{short}"),
                    });
                }
            } else {
                state.queue.retain(|e| e.user_id != user_id);
            }
        }
        // Teacher doesn't get promoted/demoted — these events are student-facing.
        ServerEvent::Promoted { .. }
        | ServerEvent::Demoted { .. }
        | ServerEvent::StudentPublishing { .. }
        | ServerEvent::Kicked { .. }
        | ServerEvent::SessionEnded
        | ServerEvent::RateLimited { .. }
        | ServerEvent::Error { .. } => {
            // No-op for teacher sidebar state; handle in a future toast layer.
        }
    }
}

// ---------------------------------------------------------------------------
// Async helpers (wasm-only, unchanged from Task 23 baseline)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
async fn go_live_flow(session_id: &str) -> Result<(), String> {
    use crate::api::{fetch_json, ApiContext, ApiError};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let cx = use_context::<ApiContext>();
    #[derive(serde::Deserialize)]
    struct GoLiveResp {
        main_publish_url: String,
        publish_password: String,
    }
    let resp: GoLiveResp = fetch_json(
        &cx, "POST", &format!("/v1/sessions/{session_id}/go-live"),
        Some(&serde_json::json!({})),
    ).await.map_err(|e: ApiError| e.to_string())?;

    let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
    let nav = win.navigator();
    let media = nav.media_devices().map_err(|e| format!("media_devices: {e:?}"))?;
    let mut constraints = web_sys::MediaStreamConstraints::new();
    constraints.video(&wasm_bindgen::JsValue::TRUE);
    constraints.audio(&wasm_bindgen::JsValue::TRUE);
    let stream_promise = media.get_user_media_with_constraints(&constraints)
        .map_err(|e| format!("getUserMedia: {e:?}"))?;
    let stream_value = JsFuture::from(stream_promise).await
        .map_err(|e| format!("getUserMedia await: {e:?}"))?;
    let stream: web_sys::MediaStream = stream_value.dyn_into()
        .map_err(|_| "stream cast".to_string())?;

    let _publisher = crate::live_room_whip::publish(
        &resp.main_publish_url, &resp.publish_password, &stream,
    ).await?;
    // 1b-γ: store publisher in a context so screen-share toggle + end-class can close it.
    Ok(())
}

#[cfg(target_arch = "wasm32")]
async fn end_class_flow(session_id: &str) -> Result<(), String> {
    use crate::api::{fetch_json, ApiContext, ApiError};
    let cx = use_context::<ApiContext>();
    let _: serde_json::Value = fetch_json(
        &cx, "POST", &format!("/v1/sessions/{session_id}/end-class"),
        Some(&serde_json::json!({})),
    ).await.map_err(|e: ApiError| e.to_string())?;
    Ok(())
}
