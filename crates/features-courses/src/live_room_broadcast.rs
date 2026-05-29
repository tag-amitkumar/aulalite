// crates/features-courses/src/live_room_broadcast.rs
//! Teacher publish UI. Web-only (wasm32). Native build renders a fallback.
//! Task 25: Adds chat / presence / hand-raise sidebars (is_teacher = true).
//! Task 4a: Persistent WebSocket connection + state hydration.

use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::live_room_hand_raise::{HandRaiseEntry, LiveRoomHandRaise};
use crate::live_room_presence::{LiveRoomPresence, PresenceParticipant};
use crate::live_room_shell::SessionStatus;
use design_system::{
    Badge, BadgeTone, Button, ButtonVariant, FormError, HeadingLevel, Loading, PageHeader,
};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// Broadcast publish state (unchanged)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum PublishState {
    Idle,
    GoingLive,
    Live {
        main_active: bool,
        screen_active: bool,
    },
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
    /// Last server-side command failure reason, surfaced as a
    /// `.system-state--error` toast above the teacher's sidebars.
    command_error: Option<String>,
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
            PublishState::Live {
                main_active: true,
                screen_active: false,
            }
        } else {
            PublishState::Idle
        }
    });

    let sidebar_state = use_signal(BroadcastSidebarState::default);

    // Pick up the session aggregate provided by `LiveSessionShell` (Task 20).
    // When present, `go_live_flow` / `end_class_flow` route through the
    // session so it owns the publisher and the POST-then-close ordering.
    let session: Option<Signal<crate::live_room_session::LiveRoomSession>> =
        try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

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
                let payload = serde_json::json!({"type": "chat", "body": body}).to_string();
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
                    serde_json::json!({"type": "delete_message", "message_id": id}).to_string();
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
                let payload = serde_json::json!({"type": "kick", "user_id": uid}).to_string();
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
        let session = session;
        move |_| {
            state.set(PublishState::GoingLive);
            #[cfg(target_arch = "wasm32")]
            {
                let session_id = session_id.clone();
                let session = session;
                let mut state_for_async = state;
                wasm_bindgen_futures::spawn_local(async move {
                    let result = go_live_flow(&session_id, session).await;
                    match result {
                        Ok(_) => state_for_async.set(PublishState::Live {
                            main_active: true,
                            screen_active: false,
                        }),
                        Err(e) => state_for_async.set(PublishState::Error(e)),
                    }
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let _ = (session_id.clone(), session);
                state.set(PublishState::Error(
                    "publishing only available on web".into(),
                ));
            }
        }
    };

    let session_id_for_end = session_id.clone();
    let sidebar_state_for_end = sidebar_state;
    let on_end = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let session_id = session_id_for_end.clone();
            let session = session;
            let mut sidebar_for_async = sidebar_state_for_end;
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = end_class_flow(&session_id, session).await {
                    // Surface the end-class failure to the operator via the
                    // existing `.system-state--error` toast.
                    let mut snap = sidebar_for_async.write();
                    snap.command_error = Some(format!("end_class: {e}"));
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (session_id_for_end.clone(), session, sidebar_state_for_end);
        }
        state.set(PublishState::Idle);
    };

    let current = state.read().clone();
    rsx! {
        div { class: "live-room-broadcast",
            PageHeader {
                kicker: "Live session".to_string(),
                title: "Broadcast".to_string(),
                subtitle: "Go live when you're ready. Students join automatically.".to_string(),
                as_tag: HeadingLevel::H2,
            }

            // Publish controls
            div { class: "live-room-broadcast-controls live-room-stage",
                match current {
                    PublishState::Idle => rsx! {
                        p { class: "broadcast-copy", "Click 'Go Live' to start streaming." }
                        Button {
                            label: "Go Live".to_string(),
                            variant: ButtonVariant::Primary,
                            on_click: on_go_live,
                        }
                    },
                    PublishState::GoingLive => rsx! {
                        Loading {
                            message: "Going live\u{2026} requesting camera + mic permissions.".to_string(),
                        }
                    },
                    PublishState::Live { main_active, screen_active } => rsx! {
                        div { class: "broadcast-status",
                            Badge {
                                label: "\u{25cf} LIVE".to_string(),
                                tone: BadgeTone::Live,
                            }
                            if main_active {
                                Badge {
                                    label: "camera+mic".to_string(),
                                    tone: BadgeTone::Success,
                                }
                            }
                            if screen_active {
                                Badge {
                                    label: "screen".to_string(),
                                    tone: BadgeTone::Info,
                                }
                            }
                        }
                        p { class: "broadcast-copy", "Streaming is active. Keep this room open until class ends." }
                        Button {
                            label: "End Class".to_string(),
                            variant: ButtonVariant::Danger,
                            on_click: on_end,
                        }
                    },
                    PublishState::Error(msg) => rsx! {
                        FormError { message: Some(msg) }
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
                {match sidebar_state.read().command_error.as_ref() {
                    Some(reason) => rsx! {
                        div { class: "system-state system-state--error",
                            "Command failed: {reason}"
                        }
                    },
                    None => rsx! {},
                }}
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
) -> std::rc::Rc<std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> {
    use std::cell::RefCell;
    use std::rc::Rc;

    // Persist the Rc across renders. Without `use_hook`, the function body
    // re-allocates a fresh Rc on every render — the live socket ends up
    // inside the first-render Rc (captured by the `use_effect` closure),
    // while the on_send / on_delete closures created on each subsequent
    // render close over a brand-new empty Rc. The user's chat sends then
    // hit `socket.borrow().is_none()` and silently drop. `use_hook`
    // returns the SAME Rc every render so all closures share state.
    let socket: Rc<RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> =
        use_hook(|| Rc::new(RefCell::new(None)));

    // Read the current access token from the ApiContext signal so the WS URL
    // carries `?access_token=<jwt>`. The backend auth middleware
    // (`require_auth`) requires this query param for WebSocket upgrades
    // because browsers cannot attach an `Authorization` header to a WS
    // handshake. Without the token the upgrade returns 401, the socket
    // never opens, and `send_text` calls silently fail — which is why
    // typed chat messages were not registering.
    let api_ctx_signal = use_context::<Signal<crate::api::ApiContext>>();

    // Lifetime guard: set on unmount so a pending reconnect task stops.
    let closed: Rc<std::cell::Cell<bool>> = use_hook(|| Rc::new(std::cell::Cell::new(false)));
    {
        let closed_d = closed.clone();
        let socket_d = socket.clone();
        use_drop(move || {
            closed_d.set(true);
            if let Some(mut s) = socket_d.borrow_mut().take() {
                s.close();
            }
        });
    }

    let socket_for_effect = socket.clone();
    let closed_for_effect = closed.clone();
    use_effect(move || {
        if socket_for_effect.borrow().is_some() {
            return;
        }
        let Some(win) = web_sys::window() else {
            return;
        };
        let origin = win
            .location()
            .origin()
            .unwrap_or_else(|_| "http://localhost:8080".into());

        let session_id_url = session_id.clone();
        let api_ctx_for_url = api_ctx_signal;
        let make_url: Rc<dyn Fn(Option<String>) -> String> = Rc::new(move |override_token| {
            let token =
                override_token.unwrap_or_else(|| api_ctx_for_url.read().id_token.clone());
            crate::live_room_session::build_ws_url(&origin, &session_id_url, &token)
        });

        // `Signal` is `Copy`; copy into a local `mut` inside the `Fn` closure
        // so we don't mutably borrow a captured variable.
        let state_cb = sidebar_state;
        let socket_evt = socket_for_effect.clone();
        let on_event: Rc<dyn Fn(crate::live_room_socket::ServerEvent)> = Rc::new(move |evt| {
            let mut state_w = state_cb;
            let mut current = state_w.write();
            apply_event_to_broadcast_state(&mut current, evt, &socket_evt);
        });

        let refresh: Rc<
            dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>>>>,
        > = Rc::new(
            || -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>>>> {
                Box::pin(crate::api::refresh_access_token())
            },
        );

        // The teacher's broadcast chrome has no dedicated banner slot yet, so
        // log status transitions to the console; the reconnect itself still
        // runs (the headline fix is auto-reconnect instead of silent death).
        let on_status: Rc<dyn Fn(crate::live_room_socket::ConnStatus)> = Rc::new(|st| {
            web_sys::console::debug_2(
                &"[live_room_broadcast] conn status:".into(),
                &format!("{st:?}").into(),
            );
        });

        crate::live_room_socket::conn::connect_reconnecting(
            socket_for_effect.clone(),
            closed_for_effect.clone(),
            make_url,
            on_event,
            refresh,
            on_status,
        );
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
            display_name,
            queue_position,
        } => {
            // Teacher sees the queue; add/remove entries as students raise/lower.
            if raised && queue_position.is_some() {
                if !state.queue.iter().any(|e| e.user_id == user_id) {
                    let label = if display_name.is_empty() {
                        let short: String = user_id.chars().take(8).collect();
                        format!("user-{short}")
                    } else {
                        display_name.clone()
                    };
                    state.queue.push(HandRaiseEntry {
                        user_id: user_id.clone(),
                        display_name: label,
                    });
                }
            } else {
                state.queue.retain(|e| e.user_id != user_id);
            }
        }
        ServerEvent::CommandFailed { command, reason } => {
            // Surface server-side command failures (e.g. demote/accept/kick)
            // as a `.system-state--error` toast above the teacher's sidebars.
            state.command_error = Some(format!("{command}: {reason}"));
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
async fn go_live_flow(
    session_id: &str,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
) -> Result<(), String> {
    use crate::api::{fetch_json, ApiContext, ApiError};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    // When the route wraps us in `LiveSessionShell`, the API context lives on
    // the session aggregate. Otherwise fall back to the bare context.
    let cx: ApiContext = match session.as_ref() {
        Some(s) => s.read().api().clone(),
        None => crate::api::use_api(),
    };

    #[derive(serde::Deserialize)]
    struct GoLiveResp {
        main_publish_url: String,
        publish_password: String,
    }
    let resp: GoLiveResp = fetch_json(
        &cx,
        "POST",
        &format!("/v1/sessions/{session_id}/go-live"),
        Some(&serde_json::json!({})),
    )
    .await
    .map_err(|e: ApiError| e.to_string())?;

    let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
    let nav = win.navigator();
    let media = nav
        .media_devices()
        .map_err(|e| format!("media_devices: {e:?}"))?;
    let mut constraints = web_sys::MediaStreamConstraints::new();
    constraints.video(&wasm_bindgen::JsValue::TRUE);
    constraints.audio(&wasm_bindgen::JsValue::TRUE);
    let stream_promise = media
        .get_user_media_with_constraints(&constraints)
        .map_err(|e| format!("getUserMedia: {e:?}"))?;
    let stream_value = JsFuture::from(stream_promise)
        .await
        .map_err(|e| format!("getUserMedia await: {e:?}"))?;
    let stream: web_sys::MediaStream = stream_value
        .dyn_into()
        .map_err(|_| "stream cast".to_string())?;

    let publisher =
        crate::live_room_whip::publish(&resp.main_publish_url, &resp.publish_password, &stream)
            .await?;

    // Hand the publisher to the session aggregate so route exit (via
    // `use_drop`) and `end_class()` can close it. If the session is absent
    // (legacy mount path), the publisher drops at the end of this scope —
    // its `Drop` impl best-effort closes the PeerConnection.
    if let Some(mut s) = session {
        s.write().set_publisher(publisher);
    } else {
        drop(publisher);
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
async fn end_class_flow(
    session_id: &str,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
) -> Result<(), String> {
    use crate::api::{fetch_json, ApiContext, ApiError};

    // Prefer the session-driven path: it closes the publisher (and any
    // WHEP viewers / sockets) locally first, then POSTs `/end-class`, so a
    // server-side teardown cannot race against a still-publishing PC.
    if let Some(mut s) = session {
        return s.write().end_class().await;
    }

    let cx = crate::api::use_api();
    let _: serde_json::Value = fetch_json(
        &cx,
        "POST",
        &format!("/v1/sessions/{session_id}/end-class"),
        Some(&serde_json::json!({})),
    )
    .await
    .map_err(|e: ApiError| e.to_string())?;
    Ok(())
}
