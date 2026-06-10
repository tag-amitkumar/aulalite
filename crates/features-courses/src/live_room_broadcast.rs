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
    /// The teacher's whiteboard, maintained from server events (snapshot on
    /// connect, echoed strokes, undo removals, clears) so a reload or
    /// reconnect restores the board instead of starting blank.
    whiteboard: crate::live_room_whiteboard::WhiteboardState,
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

    // Mic / camera toggles. They flip `enabled` on the captured tracks —
    // the WHIP publish keeps running, so muting is instant and reversible
    // without renegotiation. Reset to on whenever a new stream is captured.
    let mic_enabled = use_signal(|| true);
    let cam_enabled = use_signal(|| true);

    // The teacher's own camera/mic stream, captured by `go_live_flow` via
    // getUserMedia. Held here so the broadcast UI can render a local
    // self-preview `<video>` — previously the stream was published to MediaMTX
    // but never shown back to the teacher, so the broadcaster saw no video of
    // themselves at all.
    #[cfg(target_arch = "wasm32")]
    let self_stream: Signal<Option<web_sys::MediaStream>> = use_signal(|| None);

    #[cfg(target_arch = "wasm32")]
    let screen_stream: Signal<Option<web_sys::MediaStream>> = use_signal(|| None);

    // Attach the local stream to the self-preview element once we're live. Runs
    // after render (so the `<video>` exists) and re-runs when either the
    // publish state or the captured stream changes. Muted to avoid the teacher
    // hearing their own mic.
    #[cfg(target_arch = "wasm32")]
    {
        let state_eff = state;
        let stream_eff = self_stream;
        use_effect(move || {
            let is_live = matches!(*state_eff.read(), PublishState::Live { .. });
            let stream_opt = stream_eff.read().clone();
            if let (true, Some(stream)) = (is_live, stream_opt) {
                if let Some(el) = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id("broadcast-self-video"))
                {
                    use wasm_bindgen::JsCast;
                    if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                        media_el.set_src_object(Some(&stream));
                        media_el.set_muted(true);
                    }
                }
            }
        });
    }

    // A freshly captured stream starts with all tracks enabled — reflect that
    // in the toggle state (e.g. after re-entering Live for a new class).
    #[cfg(target_arch = "wasm32")]
    {
        let stream_eff = self_stream;
        let mut mic = mic_enabled;
        let mut cam = cam_enabled;
        use_effect(move || {
            if stream_eff.read().is_some() {
                mic.set(true);
                cam.set(true);
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    {
        let stream_eff = screen_stream;
        use_effect(move || {
            let stream_opt = stream_eff.read().clone();
            if let Some(stream) = stream_opt {
                if let Some(el) = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id("broadcast-screen-video"))
                {
                    use wasm_bindgen::JsCast;
                    if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                        media_el.set_src_object(Some(&stream));
                        media_el.set_muted(true);
                    }
                }
            }
        });
    }

    // Pick up the session aggregate provided by `LiveSessionShell` (Task 20).
    // When present, `go_live_flow` / `end_class_flow` route through the
    // session so it owns the publisher and the POST-then-close ordering.
    let session: Option<Signal<crate::live_room_session::LiveRoomSession>> =
        try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

    // Auto-capture + publish when the room is Live but this client hasn't
    // published yet. The broadcast mounts directly in `Live` whenever the
    // session is already live (e.g. started via "Start session now", or
    // re-opened mid-class) — in that path the explicit "Go Live" button never
    // appears, so without this the teacher's camera is never captured and
    // nothing is streamed or previewed. `go_live_flow` re-POSTs /go-live (a
    // no-op refresh on an already-live session the teacher owns) and runs
    // getUserMedia + WHIP. Guarded so it fires once per live entry.
    #[cfg(target_arch = "wasm32")]
    {
        let state_auto = state;
        let self_stream_auto = self_stream;
        let session_auto = session;
        let session_id_auto = props.session_id.clone();
        let publishing: std::rc::Rc<std::cell::Cell<bool>> =
            use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
        use_effect(move || {
            let is_live = matches!(*state_auto.read(), PublishState::Live { .. });
            if !is_live {
                // Reset the guard so re-entering Live (new class) re-publishes.
                publishing.set(false);
                return;
            }
            if self_stream_auto.read().is_some() || publishing.get() {
                return;
            }
            publishing.set(true);
            let session_id = session_id_auto.clone();
            let session = session_auto;
            let self_stream = self_stream_auto;
            let publishing = publishing.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = go_live_flow(&session_id, session, self_stream).await {
                    web_sys::console::warn_1(
                        &format!("[live_room_broadcast] auto-publish on live failed: {e}").into(),
                    );
                    // Allow a retry on the next render if it failed.
                    publishing.set(false);
                }
            });
        });
    }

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

    let on_whiteboard_stroke = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |stroke: crate::live_room_whiteboard::WhiteboardStroke| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload = serde_json::json!({
                    "type": "whiteboard_stroke",
                    "stroke": stroke,
                })
                .to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = stroke;
        }
    };

    let on_whiteboard_clear = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |_| {
            #[cfg(target_arch = "wasm32")]
            {
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(r#"{"type":"whiteboard_clear"}"#);
                }
            }
        }
    };

    let on_whiteboard_undo = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |_| {
            #[cfg(target_arch = "wasm32")]
            {
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(r#"{"type":"whiteboard_undo"}"#);
                }
            }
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
                let self_stream = self_stream;
                wasm_bindgen_futures::spawn_local(async move {
                    let result = go_live_flow(&session_id, session, self_stream).await;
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
            // Drop the local self-preview stream handle so the preview element
            // releases it (the publisher's close() stops the underlying tracks).
            let mut self_stream = self_stream;
            self_stream.set(None);
            let mut screen_stream = screen_stream;
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(stream) = screen_stream.write().take() {
                    stop_media_stream_tracks(&stream);
                }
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
                        // Local self-preview of the teacher's own camera. Muted
                        // (avoids mic feedback) and mirrored (the conventional
                        // self-view). The `go_live_flow` getUserMedia stream is
                        // attached to this element by the effect above.
                        div { class: "broadcast-self-wrap",
                            video {
                                id: "broadcast-self-video",
                                class: "broadcast-self-video",
                                autoplay: true,
                                muted: true,
                                playsinline: true,
                            }
                            span { class: "broadcast-self-tag", "You" }
                        }
                        // Mic / camera toggles: flip `enabled` on the captured
                        // tracks (no renegotiation, instant for viewers).
                        div { class: "broadcast-av-toggles",
                            Button {
                                label: if mic_enabled() { "Mute mic".to_string() } else { "Unmute mic".to_string() },
                                variant: if mic_enabled() { ButtonVariant::Secondary } else { ButtonVariant::Danger },
                                on_click: move |_| {
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let mut mic_enabled = mic_enabled;
                                        let next = !mic_enabled();
                                        set_tracks_enabled(&self_stream, TrackKind::Audio, next);
                                        mic_enabled.set(next);
                                    }
                                },
                            }
                            Button {
                                label: if cam_enabled() { "Camera off".to_string() } else { "Camera on".to_string() },
                                variant: if cam_enabled() { ButtonVariant::Secondary } else { ButtonVariant::Danger },
                                on_click: move |_| {
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let mut cam_enabled = cam_enabled;
                                        let next = !cam_enabled();
                                        set_tracks_enabled(&self_stream, TrackKind::Video, next);
                                        cam_enabled.set(next);
                                    }
                                },
                            }
                        }
                        if screen_active {
                            div { class: "broadcast-screen-wrap",
                                video {
                                    id: "broadcast-screen-video",
                                    class: "broadcast-screen-video",
                                    autoplay: true,
                                    muted: true,
                                    playsinline: true,
                                }
                                span { class: "broadcast-self-tag", "Screen" }
                            }
                            Button {
                                label: "Stop sharing".to_string(),
                                variant: ButtonVariant::Secondary,
                                on_click: move |_| {
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let session = session;
                                        let screen_stream = screen_stream;
                                        let mut state_for_async = state;
                                        wasm_bindgen_futures::spawn_local(async move {
                                            stop_screen_share_flow(session, screen_stream).await;
                                            state_for_async.set(PublishState::Live {
                                                main_active: true,
                                                screen_active: false,
                                            });
                                        });
                                    }
                                },
                            }
                        } else {
                            Button {
                                label: "Share screen".to_string(),
                                variant: ButtonVariant::Secondary,
                                on_click: {
                                    let session_id = session_id.clone();
                                    move |_| {
                                        #[cfg(target_arch = "wasm32")]
                                        {
                                            let session = session;
                                            let screen_stream = screen_stream;
                                            let mut state_for_async = state;
                                            let session_id = session_id.clone();
                                            wasm_bindgen_futures::spawn_local(async move {
                                                match start_screen_share_flow(
                                                    &session_id,
                                                    session,
                                                    screen_stream,
                                                )
                                                .await
                                                {
                                                    Ok(()) => state_for_async.set(PublishState::Live {
                                                        main_active: true,
                                                        screen_active: true,
                                                    }),
                                                    Err(e) => state_for_async.set(PublishState::Error(e)),
                                                }
                                            });
                                        }
                                        #[cfg(not(target_arch = "wasm32"))]
                                        let _ = &session_id;
                                    }
                                },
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

            crate::live_room_whiteboard::LiveRoomWhiteboard {
                state: sidebar_state.read().whiteboard.clone(),
                is_teacher: true,
                on_emit_stroke: EventHandler::new(on_whiteboard_stroke),
                on_clear: EventHandler::new(on_whiteboard_clear),
                on_undo: EventHandler::new(on_whiteboard_undo),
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
            let token = override_token.unwrap_or_else(|| api_ctx_for_url.read().id_token.clone());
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
        ServerEvent::WhiteboardStroke { stroke } => {
            // Echo of the teacher's own stroke (or another co-teacher tab).
            // `append_stroke` is idempotent in effect here: the component's
            // local board is replaced by this state on the next props sync,
            // and the stroke appears exactly once.
            let mapped = crate::live_room_view::map_socket_stroke(stroke);
            let _ = crate::live_room_whiteboard::append_stroke(&mut state.whiteboard, mapped);
        }
        ServerEvent::WhiteboardSnapshot { strokes } => {
            let mapped = strokes
                .into_iter()
                .map(crate::live_room_view::map_socket_stroke)
                .collect();
            crate::live_room_whiteboard::apply_snapshot(&mut state.whiteboard, mapped);
        }
        ServerEvent::WhiteboardStrokeRemoved { stroke_id } => {
            crate::live_room_whiteboard::remove_stroke(&mut state.whiteboard, &stroke_id);
        }
        ServerEvent::WhiteboardClear => {
            crate::live_room_whiteboard::clear_board(&mut state.whiteboard);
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
// Mic / camera track toggling — wasm32 only
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq)]
enum TrackKind {
    Audio,
    Video,
}

/// Flip `enabled` on every captured track of the given kind. Disabling an
/// outgoing track makes WebRTC send silence/black frames — viewers see the
/// mute instantly and re-enabling needs no renegotiation.
#[cfg(target_arch = "wasm32")]
fn set_tracks_enabled(
    stream: &Signal<Option<web_sys::MediaStream>>,
    kind: TrackKind,
    enabled: bool,
) {
    use wasm_bindgen::JsCast;
    let Some(stream) = stream.read().clone() else {
        return;
    };
    let tracks = match kind {
        TrackKind::Audio => stream.get_audio_tracks(),
        TrackKind::Video => stream.get_video_tracks(),
    };
    for i in 0..tracks.length() {
        if let Ok(track) = tracks.get(i).dyn_into::<web_sys::MediaStreamTrack>() {
            track.set_enabled(enabled);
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
    mut self_stream: Signal<Option<web_sys::MediaStream>>,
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
        #[serde(rename = "screen_publish_url")]
        _screen_publish_url: String,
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

    // Surface the captured stream for the local self-preview before publishing.
    // `MediaStream::clone` clones the JS handle (same underlying tracks), so the
    // preview and the WHIP sender share one camera capture.
    self_stream.set(Some(stream.clone()));

    let publisher = match crate::live_room_whip::publish(
        &resp.main_publish_url,
        &resp.publish_password,
        &stream,
    )
    .await
    {
        Ok(publisher) => publisher,
        Err(e) => {
            // Publish failed after getUserMedia succeeded. Stop the captured
            // camera/mic tracks and clear the self-preview so the browser
            // capture indicator turns off and the auto-publish effect (which
            // only re-fires when self_stream is None) can retry. Without this
            // the camera stays lit for a session that is never published.
            stop_media_stream_tracks(&stream);
            self_stream.set(None);
            return Err(e);
        }
    };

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
async fn start_screen_share_flow(
    session_id: &str,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
    mut screen_stream: Signal<Option<web_sys::MediaStream>>,
) -> Result<(), String> {
    use crate::api::{fetch_json, ApiContext, ApiError};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let cx: ApiContext = match session.as_ref() {
        Some(s) => s.read().api().clone(),
        None => crate::api::use_api(),
    };

    #[derive(serde::Deserialize)]
    struct GoLiveResp {
        screen_publish_url: String,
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
    let media = win
        .navigator()
        .media_devices()
        .map_err(|e| format!("media_devices: {e:?}"))?;
    let mut constraints = web_sys::DisplayMediaStreamConstraints::new();
    constraints.video(&wasm_bindgen::JsValue::TRUE);
    constraints.audio(&wasm_bindgen::JsValue::FALSE);
    let stream_value = JsFuture::from(
        media
            .get_display_media_with_constraints(&constraints)
            .map_err(|e| format!("getDisplayMedia: {e:?}"))?,
    )
    .await
    .map_err(|e| format!("getDisplayMedia await: {e:?}"))?;
    let stream: web_sys::MediaStream = stream_value
        .dyn_into()
        .map_err(|_| "display stream cast".to_string())?;

    screen_stream.set(Some(stream.clone()));
    let publisher = match crate::live_room_whip::publish(
        &resp.screen_publish_url,
        &resp.publish_password,
        &stream,
    )
    .await
    {
        Ok(publisher) => publisher,
        Err(e) => {
            stop_media_stream_tracks(&stream);
            screen_stream.set(None);
            return Err(e);
        }
    };

    if let Some(mut s) = session {
        s.write().set_screen_publisher(publisher);
    } else {
        drop(publisher);
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
async fn stop_screen_share_flow(
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
    mut screen_stream: Signal<Option<web_sys::MediaStream>>,
) {
    if let Some(stream) = screen_stream.write().take() {
        stop_media_stream_tracks(&stream);
    }
    if let Some(mut s) = session {
        s.write().stop_screen_share().await;
    }
}

/// Stop every track of a captured `MediaStream` so the browser releases the
/// camera / microphone. Used to clean up when publishing fails after capture
/// (the success path hands the stream to `WhipPublisher`, which stops the
/// tracks on close/drop instead).
#[cfg(target_arch = "wasm32")]
fn stop_media_stream_tracks(stream: &web_sys::MediaStream) {
    use wasm_bindgen::JsCast;
    let tracks = stream.get_tracks();
    for i in 0..tracks.length() {
        if let Ok(track) = tracks.get(i).dyn_into::<web_sys::MediaStreamTrack>() {
            track.stop();
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn end_class_flow(
    session_id: &str,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
) -> Result<(), String> {
    use crate::api::{fetch_json, ApiError};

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
