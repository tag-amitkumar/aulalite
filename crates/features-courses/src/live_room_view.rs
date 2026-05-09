// crates/features-courses/src/live_room_view.rs
//! Student watch UI. Picks WebRTC (WHEP) or HLS based on transport_mode.
//! Task 24: Adds chat / presence / hand-raise sidebars driven by LiveRoomState.
//! WebSocket state hydration is a TODO deferred to the 1b-γ exit-checklist.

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
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Root component
// ---------------------------------------------------------------------------

pub fn LiveRoomView(props: LiveRoomViewProps) -> Element {
    // TODO 1b-γ exit-checklist: persistent WebSocket connection + state hydration.
    // For now, state is default-initialised and sidebars are rendered with no-op
    // closures. The socket wiring lands once we have a stable persistent-conn API.
    let state = use_signal(LiveRoomState::default);

    let video_body = match props.transport_mode.as_str() {
        "webrtc" => render_webrtc(&props),
        "hls" => render_hls(&props),
        other => rsx! { div { class: "form-error", "Unknown transport mode: {other}" } },
    };

    // No-op closures — Task 25 / exit-checklist will replace these with real
    // WebSocket sends once the persistent-socket abstraction is in place.
    let send_no_op = EventHandler::new(|_body: String| {});
    let delete_no_op = EventHandler::new(|_id: String| {});
    let raise_no_op = EventHandler::new(|_raise: bool| {});
    let accept_no_op = EventHandler::new(|_uid: String| {});
    let demote_no_op = EventHandler::new(|_uid: String| {});

    rsx! {
        div { class: "live-room-view",
            h2 { class: "live-pill", "● LIVE" }

            // Main video area
            div { class: "live-room-video-area",
                {video_body}
            }

            // Sidebars
            div { class: "live-room-sidebars",
                LiveRoomChat {
                    messages: state.read().messages.clone(),
                    is_teacher: state.read().is_teacher,
                    on_send: send_no_op,
                    on_delete: delete_no_op,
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
                    on_raise: raise_no_op,
                    on_accept: accept_no_op,
                    on_demote: demote_no_op,
                }
            }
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
