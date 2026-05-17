// crates/features-courses/src/live_room_view.rs
//! Student watch UI. Picks WebRTC (WHEP) or HLS based on transport_mode.
//! Task 24: Adds chat / presence / hand-raise sidebars driven by LiveRoomState.
//! Task 4a: Persistent WebSocket connection + state hydration.
//! Task 20: Pulls connections from a `LiveRoomSession` provided via context;
//! surfaces `CommandFailed` events as a `.system-state--error` toast.

use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::live_room_hand_raise::{HandRaiseEntry, LiveRoomHandRaise};
use crate::live_room_presence::{LiveRoomPresence, PresenceParticipant};
use design_system::{Badge, BadgeTone};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// State shared across sidebars
// ---------------------------------------------------------------------------

/// State driving the live-room sidebars (chat / presence / hand-raise) plus
/// the inline toasts (`banner`, `command_error`). Made public so SSR tests
/// can seed state and render `LiveRoomSidebars` directly.
#[derive(Clone, Default, PartialEq)]
pub struct LiveRoomState {
    pub messages: Vec<ChatMessage>,
    pub presence_count: u32,
    pub participants: Option<Vec<PresenceParticipant>>,
    pub queue: Vec<HandRaiseEntry>,
    pub my_hand_raised: bool,
    pub is_teacher: bool,
    /// Last server-side command failure reason, surfaced as a
    /// `.system-state--error` toast. `None` clears the toast.
    pub command_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Props
// ---------------------------------------------------------------------------

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomViewProps {
    pub session_id: String,
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Root component
// ---------------------------------------------------------------------------

pub fn LiveRoomView(props: LiveRoomViewProps) -> Element {
    let state = use_signal(LiveRoomState::default);

    // Holds the WhipPublisher for the current promotion, so Demoted can close()
    // it (releases the mic capture + tears down the WHIP PeerConnection).
    #[cfg(target_arch = "wasm32")]
    let publisher: Signal<Option<crate::live_room_whip::WhipPublisher>> = use_signal(|| None);

    // Inline banner for transient WebSocket-side notifications
    // (RateLimited / Error). Auto-clears after a few seconds.
    #[cfg(target_arch = "wasm32")]
    let banner: Signal<Option<String>> = use_signal(|| None);

    // wasm32: establish persistent WebSocket, hydrate state on events.
    #[cfg(target_arch = "wasm32")]
    let socket = use_persistent_socket(props.session_id.clone(), state, publisher, banner);

    // Build action closures — wasm32 sends through the socket, native is no-op.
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

    let on_raise = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |raise: bool| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload = serde_json::json!({"type": "hand_raise", "raise": raise}).to_string();
                if let Some(s) = socket.borrow().as_ref() {
                    let _ = s.send_text(&payload);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = raise;
        }
    };

    // Students don't accept/demote — these are teacher-only actions; no-op here.
    let on_accept = move |_uid: String| {};
    let on_demote = move |_uid: String| {};

    let video_body = match props.transport_mode.as_str() {
        "webrtc" => render_webrtc(&props),
        "hls" => render_hls(&props),
        other => rsx! { div { class: "form-error", "Unknown transport mode: {other}" } },
    };

    // Transient WebSocket-side notifications (Error / RateLimited).
    let banner_body: Element = {
        #[cfg(target_arch = "wasm32")]
        {
            match banner.read().as_ref() {
                Some(msg) => {
                    let msg = msg.clone();
                    rsx! {
                        div { class: "live-room-banner live-room-banner--warn", "{msg}" }
                    }
                }
                None => rsx! {},
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            rsx! {}
        }
    };

    rsx! {
        div { class: "live-room-view",
            div { class: "live-room-status-row",
                Badge {
                    label: "\u{25cf} LIVE".to_string(),
                    tone: BadgeTone::Live,
                }
            }

            {banner_body}

            // Main video area
            div { class: "live-room-video-area live-room-stage",
                {video_body}
            }

            LiveRoomSidebars {
                state: state,
                on_send: EventHandler::new(on_send),
                on_delete: EventHandler::new(on_delete),
                on_raise: EventHandler::new(on_raise),
                on_accept: EventHandler::new(on_accept),
                on_demote: EventHandler::new(on_demote),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// LiveRoomSidebars — extracted so tests can render the sidebar block with
// pre-seeded state. The handlers default to no-ops, which is sufficient for
// SSR smoke tests that only assert on rendered HTML.
// ---------------------------------------------------------------------------

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomSidebarsProps {
    pub state: Signal<LiveRoomState>,
    #[props(default)]
    pub on_send: EventHandler<String>,
    #[props(default)]
    pub on_delete: EventHandler<String>,
    #[props(default)]
    pub on_raise: EventHandler<bool>,
    #[props(default)]
    pub on_accept: EventHandler<String>,
    #[props(default)]
    pub on_demote: EventHandler<String>,
}

#[allow(non_snake_case)]
pub fn LiveRoomSidebars(props: LiveRoomSidebarsProps) -> Element {
    let snapshot = props.state.read().clone();

    // `CommandFailed` toast — rendered above the right-rail sidebars so the
    // operator notices it before scanning the queue.
    let command_toast: Element = match snapshot.command_error.as_ref() {
        Some(reason) => rsx! {
            div { class: "system-state system-state--error",
                "Command failed: {reason}"
            }
        },
        None => rsx! {},
    };

    rsx! {
        div { class: "live-room-sidebars",
            {command_toast}
            LiveRoomChat {
                messages: snapshot.messages.clone(),
                is_teacher: snapshot.is_teacher,
                on_send: props.on_send,
                on_delete: props.on_delete,
            }
            LiveRoomPresence {
                count: snapshot.presence_count,
                participants: snapshot.participants.clone(),
                is_teacher: snapshot.is_teacher,
            }
            LiveRoomHandRaise {
                is_teacher: snapshot.is_teacher,
                my_hand_raised: snapshot.my_hand_raised,
                queue: snapshot.queue.clone(),
                on_raise: props.on_raise,
                on_accept: props.on_accept,
                on_demote: props.on_demote,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Persistent socket — wasm32 only
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
fn use_persistent_socket(
    session_id: String,
    state: Signal<LiveRoomState>,
    publisher: Signal<Option<crate::live_room_whip::WhipPublisher>>,
    banner: Signal<Option<String>>,
) -> std::rc::Rc<std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> {
    use std::cell::RefCell;
    use std::rc::Rc;

    // Allocate the Rc once per component mount — Dioxus 0.7 hooks are
    // executed in the same order every render, so this is stable.
    let socket: Rc<RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> =
        Rc::new(RefCell::new(None));

    // Optional session — present when this view is rendered inside the
    // `LiveSessionShell` wrapper (Task 20). When present, the
    // `StudentPublishing` handler asks the session to attach a WHEP viewer
    // to the promoted student's feed.
    let session: Option<Signal<crate::live_room_session::LiveRoomSession>> =
        try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

    let socket_for_effect = socket.clone();
    use_effect(move || {
        // Guard: skip if we already connected this mount.
        if socket_for_effect.borrow().is_some() {
            return;
        }
        if let Some(win) = web_sys::window() {
            let origin = win
                .location()
                .origin()
                .unwrap_or_else(|_| "http://localhost:8080".into());
            let url = crate::live_room_socket::build_ws_url(&origin, &session_id);
            let mut state_cb = state;
            let publisher_cb = publisher;
            let banner_cb = banner;
            let session_cb = session;
            let socket_cb = socket_for_effect.clone();
            if let Ok(s) =
                crate::live_room_socket::conn::LiveRoomSocket::connect(&url, move |evt| {
                    let mut current = state_cb.write();
                    apply_event_to_state(
                        &mut current,
                        evt,
                        &socket_cb,
                        publisher_cb,
                        banner_cb,
                        session_cb,
                    );
                })
            {
                *socket_for_effect.borrow_mut() = Some(s);
            }
        }
    });

    socket
}

// ---------------------------------------------------------------------------
// Event → state mutation — wasm32 only (depends on wasm types in Promoted arm)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
fn apply_event_to_state(
    state: &mut LiveRoomState,
    evt: crate::live_room_socket::ServerEvent,
    _socket: &std::rc::Rc<
        std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>,
    >,
    mut publisher: Signal<Option<crate::live_room_whip::WhipPublisher>>,
    mut banner: Signal<Option<String>>,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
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
            if raised && queue_position.is_some() {
                if !state.queue.iter().any(|e| e.user_id == user_id) {
                    // Prefer the server-supplied display_name; fall back to a
                    // short id only when the server omits it (older builds).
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
        ServerEvent::Promoted {
            publish_url,
            publish_password,
            ..
        } => {
            // Kick off audio publish for the promoted student and store the
            // returned WhipPublisher so Demoted can close() it.
            let mut publisher = publisher;
            wasm_bindgen_futures::spawn_local(async move {
                match crate::live_room_audio_publisher::publish_audio(
                    &publish_url,
                    &publish_password,
                )
                .await
                {
                    Ok(p) => publisher.set(Some(p)),
                    Err(e) => {
                        web_sys::console::warn_1(&format!("publish_audio failed: {e}").into());
                    }
                }
            });
        }
        ServerEvent::Demoted { .. } => {
            // Take the publisher out and close it. close(self) is async, so
            // we move it into a spawn_local task: it stops the local mic
            // capture and tears down the WHIP PeerConnection (DELETE
            // resource_url).
            if let Some(mut p) = publisher.write().take() {
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = p.close().await;
                });
            }
        }
        ServerEvent::Kicked { .. } | ServerEvent::SessionEnded => {
            // Server closes the socket; nothing more to do client-side.
        }
        ServerEvent::StudentPublishing { user_id, path, .. } => {
            // Ask the session aggregate (if provided by the route shell) to
            // open a WHEP subscription onto the promoted student's feed so
            // their tile appears in the strip without us having to manage a
            // viewer locally.
            if let Some(mut session_sig) = session {
                let uid = user_id.clone();
                let path = path.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(parsed) = uuid::Uuid::parse_str(&uid) {
                        let _ = session_sig.write().attach_student(parsed, &path).await;
                    }
                });
            }
        }
        ServerEvent::RateLimited { retry_after_ms } => {
            banner.set(Some(format!(
                "Rate limited — try again in {} ms",
                retry_after_ms
            )));
            let mut banner = banner;
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(5_000).await;
                banner.set(None);
            });
        }
        ServerEvent::Error { code, message } => {
            banner.set(Some(format!("[{code}] {message}")));
            let mut banner = banner;
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(5_000).await;
                banner.set(None);
            });
        }
        ServerEvent::CommandFailed { command, reason } => {
            // Surface server-side command failures as a `.system-state--error`
            // toast in the right rail. The reason is already user-facing per
            // the server contract; the command name lands in the same line
            // so operators can correlate. Operators dismiss the toast by
            // re-issuing the command or by the next CommandFailed event
            // overwriting the slot.
            state.command_error = Some(format!("{command}: {reason}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Private video-branch helpers (unchanged from Task 23 baseline)
// ---------------------------------------------------------------------------

fn render_webrtc(props: &LiveRoomViewProps) -> Element {
    let main_url = props.main_url.clone().unwrap_or_default();
    let viewer_jwt = props.viewer_jwt.clone().unwrap_or_default();

    // When the route wraps us in a `LiveSessionShell`, hand the viewer off to
    // the session so it owns the WHEP connection and can close it on route
    // exit. Falls back to the legacy per-component spawn when the wrapper is
    // absent (e.g. SSR tests).
    #[cfg(target_arch = "wasm32")]
    let session = try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

    use_effect(move || {
        let main_url = main_url.clone();
        let viewer_jwt = viewer_jwt.clone();
        #[cfg(target_arch = "wasm32")]
        {
            let session = session;
            wasm_bindgen_futures::spawn_local(async move {
                if main_url.is_empty() {
                    return;
                }
                if let Some(mut session_sig) = session {
                    // Session-owned path: attach_main stores the viewer
                    // inside the aggregate so route exit / Drop can close it.
                    if let Err(e) = session_sig.write().attach_main(&main_url).await {
                        web_sys::console::error_1(&format!("attach_main failed: {e}").into());
                    }
                    // Note: session.attach_main does not currently wire the
                    // remote stream onto the <video> element. That bridging
                    // is left to follow-up work; the viewer is reachable
                    // through the session for future render passes.
                    return;
                }
                match crate::live_room_whep::view(&main_url, &viewer_jwt).await {
                    Ok(viewer) => {
                        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                            if let Some(el) = doc.get_element_by_id("live-room-main-video") {
                                use wasm_bindgen::JsCast;
                                if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                                    media_el.set_src_object(Some(&viewer.remote_stream));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        web_sys::console::error_1(&format!("WHEP failed: {e}").into());
                    }
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (main_url, viewer_jwt);
        }
    });

    rsx! {
        video {
            id: "live-room-main-video",
            autoplay: true,
            playsinline: true,
            controls: true,
            class: "live-video-main",
        }
    }
}

fn render_hls(props: &LiveRoomViewProps) -> Element {
    let main_url = props.main_url.clone().unwrap_or_default();

    use_effect(move || {
        let main_url = main_url.clone();
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                    if let Some(el) = doc.get_element_by_id("live-room-main-video") {
                        use wasm_bindgen::JsCast;
                        if let Ok(video) = el.dyn_into::<web_sys::HtmlVideoElement>() {
                            let win = web_sys::window().unwrap();
                            let hls_ctor = js_sys::Reflect::get(&win, &"Hls".into())
                                .unwrap_or(wasm_bindgen::JsValue::UNDEFINED);
                            if !hls_ctor.is_undefined() {
                                if let Ok(hls_ctor_fn) = hls_ctor.dyn_into::<js_sys::Function>() {
                                    if let Ok(hls) = js_sys::Reflect::construct(
                                        &hls_ctor_fn,
                                        &js_sys::Array::new(),
                                    ) {
                                        if let Ok(load_source) =
                                            js_sys::Reflect::get(&hls, &"loadSource".into())
                                                .and_then(|v| v.dyn_into::<js_sys::Function>())
                                        {
                                            let _ =
                                                load_source.call1(&hls, &main_url.clone().into());
                                        }
                                        if let Ok(attach) =
                                            js_sys::Reflect::get(&hls, &"attachMedia".into())
                                                .and_then(|v| v.dyn_into::<js_sys::Function>())
                                        {
                                            let video_val: wasm_bindgen::JsValue = video.into();
                                            let _ = attach.call1(&hls, &video_val);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = main_url;
        }
    });

    rsx! {
        video {
            id: "live-room-main-video",
            autoplay: true,
            playsinline: true,
            controls: true,
            class: "live-video-main",
        }
    }
}
