// crates/features-courses/src/live_room_video_fx.rs
//! Background blur / virtual-background bridge binding.
//!
//! Marshals calls to the `window.aula.blur` JS bridge
//! (`shell-web/public/assets/blur-bridge.js`) via `js_sys::Reflect`, mirroring
//! how `live_room_view::render_hls` drives `window.Hls`. The bridge runs
//! MediaPipe selfie segmentation in JS and returns a processed `MediaStream`
//! (canvas video + the original audio). Every failure path degrades to "no FX"
//! — the caller then publishes the raw camera — so background effects can never
//! break the broadcast.
//!
//! Mode strings are the wire contract with the bridge: `"off" | "blur" | "image"`.

/// Background-FX mode the teacher has selected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FxMode {
    Off,
    Blur,
    Image,
}

impl FxMode {
    pub fn as_wire(self) -> &'static str {
        match self {
            FxMode::Off => "off",
            FxMode::Blur => "blur",
            FxMode::Image => "image",
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::MediaStream;

    /// The `window.aula.blur` object, or `None` if the bridge script didn't load.
    fn blur_obj() -> Option<js_sys::Object> {
        let win = web_sys::window()?;
        let aula = js_sys::Reflect::get(&win, &JsValue::from_str("aula")).ok()?;
        if aula.is_undefined() || aula.is_null() {
            return None;
        }
        let blur = js_sys::Reflect::get(&aula, &JsValue::from_str("blur")).ok()?;
        if blur.is_undefined() || blur.is_null() {
            return None;
        }
        blur.dyn_into::<js_sys::Object>().ok()
    }

    fn call(obj: &js_sys::Object, name: &str, args: &js_sys::Array) -> Option<JsValue> {
        let func = js_sys::Reflect::get(obj, &JsValue::from_str(name)).ok()?;
        let func = func.dyn_into::<js_sys::Function>().ok()?;
        js_sys::Reflect::apply(&func, obj, args).ok()
    }

    /// True when the bridge loaded and the browser can run the pipeline.
    pub fn is_supported() -> bool {
        match blur_obj() {
            Some(obj) => call(&obj, "isSupported", &js_sys::Array::new())
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            None => false,
        }
    }

    /// Start FX on `stream` in `mode`. Returns the processed stream, or a clone
    /// of the original when FX is unavailable so the caller always has a stream
    /// to publish.
    pub async fn start(stream: &MediaStream, mode: &str, bg_url: &str) -> MediaStream {
        let Some(obj) = blur_obj() else {
            return stream.clone();
        };
        let args = js_sys::Array::new();
        args.push(stream);
        args.push(&JsValue::from_str(mode));
        args.push(&JsValue::from_str(bg_url));
        let Some(ret) = call(&obj, "start", &args) else {
            return stream.clone();
        };
        // `start()` resolves to a Promise<MediaStream>.
        let resolved = match ret.dyn_into::<js_sys::Promise>() {
            Ok(p) => match JsFuture::from(p).await {
                Ok(v) => v,
                Err(_) => return stream.clone(),
            },
            Err(v) => v,
        };
        resolved
            .dyn_into::<MediaStream>()
            .unwrap_or_else(|_| stream.clone())
    }

    pub fn set_mode(mode: &str) {
        if let Some(obj) = blur_obj() {
            let args = js_sys::Array::new();
            args.push(&JsValue::from_str(mode));
            let _ = call(&obj, "setMode", &args);
        }
    }

    pub fn set_background(url: &str) {
        if let Some(obj) = blur_obj() {
            let args = js_sys::Array::new();
            args.push(&JsValue::from_str(url));
            let _ = call(&obj, "setBackground", &args);
        }
    }

    pub fn stop() {
        if let Some(obj) = blur_obj() {
            let _ = call(&obj, "stop", &js_sys::Array::new());
        }
    }
}

// Host (non-wasm) build: only `is_supported` is referenced outside a
// `cfg(target_arch = "wasm32")` block (the broadcast UI uses it to decide
// whether to show the control). The stream-bearing calls live behind wasm gates.
#[cfg(not(target_arch = "wasm32"))]
mod imp {
    pub fn is_supported() -> bool {
        false
    }
}

pub use imp::*;
