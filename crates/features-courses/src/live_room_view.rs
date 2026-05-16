// crates/features-courses/src/live_room_view.rs
//! Student watch UI. Picks WebRTC (WHEP) or HLS based on transport_mode.
//! Task 24: Adds chat / presence / hand-raise sidebars driven by LiveRoomState.
//! Task 4a: Persistent WebSocket connection + state hydration.

use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::live_room_hand_raise::{HandRaiseEntry, LiveRoomHandRaise};
use crate::live_room_presence::{LiveRoomPresence, PresenceParticipant};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// State shared across sidebars
// ---------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq)]
struct LiveRoomState {
    messages: Vec<ChatMessage>,
    presence_count: u32,
    participants: Option<Vec<PresenceParticipant>>,
    queue: Vec<HandRaiseEntry>,
    my_hand_raised: bool,
    is_teacher: bool,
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
    let publisher: Signal<Option<crate::live_room_whip::WhipPublisher>> =
        use_signal(|| None);

    // Inline banner for transient WebSocket-side notifications
    // (RateLimited / Error). Auto-clears after a few seconds.
    #[cfg(target_arch = "wasm32")]
    let banner: Signal<Option<String>> = use_signal(|| None);

    // wasm32: establish persistent WebSocket, hydrate state on events.
    #[cfg(target_arch = "wasm32")]
    let socket = use_persistent_socket(
        props.session_id.clone(),
        state,
        publisher,
        banner,
    );

    // Build action closures — wasm32 sends through the socket, native is no-op.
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

    let on_raise = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        move |raise: bool| {
            #[cfg(target_arch = "wasm32")]
            {
                let payload =
                    serde_json::json!({"type": "hand_raise", "raise": raise}).to_string();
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
            h2 { class: "live-pill", "● LIVE" }

            {banner_body}

            // Main video area
            div { class: "live-room-video-area",
                {video_body}
            }

            // Sidebars
            div { class: "live-room-sidebars",
                LiveRoomChat {
                    messages: state.read().messages.clone(),
                    is_teacher: state.read().is_teacher,
                    on_send: on_send,
                    on_delete: on_delete,
                }
                LiveRoomPresence {
                    count: state.read().presence_count,
                    participants: state.read().participants.clone(),
                    is_teacher: state.read().is_teacher,
                }
                LiveRoomHandRaise {
                    is_teacher: state.read().is_teacher,
                    my_hand_raised: state.read().my_hand_raised,
                    queue: state.read().queue.clone(),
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
fn use_persistent_socket(
    session_id: String,
    state: Signal<LiveRoomState>,
    publisher: Signal<Option<crate::live_room_whip::WhipPublisher>>,
    banner: Signal<Option<String>>,
) -> std::rc::Rc<std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>>
{
    use std::cell::RefCell;
    use std::rc::Rc;

    // Allocate the Rc once per component mount — Dioxus 0.7 hooks are
    // executed in the same order every render, so this is stable.
    let socket: Rc<RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> =
        Rc::new(RefCell::new(None));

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
            let socket_cb = socket_for_effect.clone();
            if let Ok(s) = crate::live_room_socket::conn::LiveRoomSocket::connect(
                &url,
                move |evt| {
                    let mut current = state_cb.write();
                    apply_event_to_state(
                        &mut current,
                        evt,
                        &socket_cb,
                        publisher_cb,
                        banner_cb,
                    );
                },
            ) {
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
                        web_sys::console::warn_1(
                            &format!("publish_audio failed: {e}").into(),
                        );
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
        ServerEvent::StudentPublishing { .. } => {
            // 1b-γ.1: spawn WHEP viewer + attach to video element.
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
    }
}

// ---------------------------------------------------------------------------
// Private video-branch helpers (unchanged from Task 23 baseline)
// ---------------------------------------------------------------------------

fn render_webrtc(props: &LiveRoomViewProps) -> Element {
    let main_url = props.main_url.clone().unwrap_or_default();
    let viewer_jwt = props.viewer_jwt.clone().unwrap_or_default();

    use_effect(move || {
        let main_url = main_url.clone();
        let viewer_jwt = viewer_jwt.clone();
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                if main_url.is_empty() { return; }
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
                                    if let Ok(hls) = js_sys::Reflect::construct(&hls_ctor_fn, &js_sys::Array::new()) {
                                        if let Ok(load_source) = js_sys::Reflect::get(&hls, &"loadSource".into())
                                            .and_then(|v| v.dyn_into::<js_sys::Function>())
                                        {
                                            let _ = load_source.call1(&hls, &main_url.clone().into());
                                        }
                                        if let Ok(attach) = js_sys::Reflect::get(&hls, &"attachMedia".into())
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
