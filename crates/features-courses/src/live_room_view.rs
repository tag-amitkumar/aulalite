// crates/features-courses/src/live_room_view.rs
//! Student watch UI. Picks WebRTC (WHEP) or HLS based on transport_mode.

use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomViewProps {
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
}

pub fn LiveRoomView(props: LiveRoomViewProps) -> Element {
    let body = match props.transport_mode.as_str() {
        "webrtc" => render_webrtc(&props),
        "hls" => render_hls(&props),
        other => rsx! { div { class: "form-error", "Unknown transport mode: {other}" } },
    };
    rsx! {
        div { class: "live-room-view",
            h2 { class: "live-pill", "● LIVE" }
            {body}
        }
    }
}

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
