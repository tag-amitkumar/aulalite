// crates/features-courses/src/live_room_broadcast.rs
//! Teacher publish UI. Web-only (wasm32). Native build renders a fallback.
//! Task 25: Adds chat / presence / hand-raise sidebars (is_teacher = true).
//! WebSocket wiring uses no-op closures for 1b-γ minimum.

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

    // TODO 1b-γ exit-checklist: persistent WebSocket connection + state hydration.
    // Sidebar state starts empty; real hydration requires a persistent socket per
    // session. The one-shot send pattern was considered but omitted to keep the
    // build clean — the persistent-socket refactor is the exit-checklist follow-up.
    let sidebar_state = use_signal(BroadcastSidebarState::default);

    // No-op sidebar action closures — teacher view, so is_teacher = true throughout.
    // These will be replaced by real WebSocket sends in the exit-checklist polish.
    let send_no_op = EventHandler::new(|_body: String| {});
    let delete_no_op = EventHandler::new(|_id: String| {});
    // Hand-raise: teachers don't raise their own hand; on_raise is unreachable
    // from the teacher branch of LiveRoomHandRaise but the prop is required.
    let raise_no_op = EventHandler::new(|_raise: bool| {});
    let accept_no_op = EventHandler::new(|_uid: String| {});
    let demote_no_op = EventHandler::new(|_uid: String| {});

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
                    on_send: send_no_op,
                    on_delete: delete_no_op,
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
                    on_raise: raise_no_op,
                    on_accept: accept_no_op,
                    on_demote: demote_no_op,
                }
            }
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
