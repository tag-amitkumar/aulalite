// crates/features-courses/src/live_room_whip.rs
//! WHIP (WebRTC HTTP Ingest) client. Posts an SDP offer to MediaMTX,
//! receives an SDP answer, and streams local MediaStream tracks.
//!
//! Out-of-runtime errors return `Result<_, String>` for easy display.

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        MediaStream, RtcConfiguration, RtcPeerConnection, RtcSdpType,
        RtcSessionDescriptionInit,
    };

    pub struct WhipPublisher {
        pub pc: RtcPeerConnection,
        pub resource_url: Option<String>,
    }

    pub async fn publish(
        whip_url: &str,
        password: &str,
        local_stream: &MediaStream,
    ) -> Result<WhipPublisher, String> {
        let cfg = RtcConfiguration::new();
        let pc = RtcPeerConnection::new_with_configuration(&cfg)
            .map_err(|e| format!("RtcPeerConnection: {e:?}"))?;
        let tracks = local_stream.get_tracks();
        for i in 0..tracks.length() {
            let track = tracks.get(i);
            let track: web_sys::MediaStreamTrack = track.dyn_into()
                .map_err(|_| "track cast".to_string())?;
            pc.add_track_0(&track, local_stream);
        }

        let offer = JsFuture::from(pc.create_offer()).await
            .map_err(|e| format!("create_offer: {e:?}"))?;
        let offer: RtcSessionDescriptionInit = offer.dyn_into()
            .map_err(|_| "offer cast".to_string())?;
        JsFuture::from(pc.set_local_description(&offer)).await
            .map_err(|e| format!("set_local_description: {e:?}"))?;
        let local_sdp = pc.local_description()
            .ok_or_else(|| "no local SDP".to_string())?
            .sdp();

        let mut init = web_sys::RequestInit::new();
        init.method("POST");
        init.body(Some(&wasm_bindgen::JsValue::from_str(&local_sdp)));
        let headers = web_sys::Headers::new()
            .map_err(|e| format!("headers: {e:?}"))?;
        headers.set("Content-Type", "application/sdp")
            .map_err(|e| format!("set Content-Type: {e:?}"))?;
        if !password.is_empty() {
            use base64::Engine;
            let token = base64::engine::general_purpose::STANDARD
                .encode(format!(":{password}"));
            headers.set("Authorization", &format!("Basic {token}"))
                .map_err(|e| format!("set Authorization: {e:?}"))?;
        }
        init.headers(&headers);
        let req = web_sys::Request::new_with_str_and_init(whip_url, &init)
            .map_err(|e| format!("Request: {e:?}"))?;
        let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
        let resp_value = JsFuture::from(win.fetch_with_request(&req)).await
            .map_err(|e| format!("fetch: {e:?}"))?;
        let resp: web_sys::Response = resp_value.dyn_into()
            .map_err(|_| "response cast".to_string())?;
        if !resp.ok() {
            return Err(format!("WHIP returned {}", resp.status()));
        }
        let location = resp.headers().get("Location").ok().flatten();
        let answer_text_promise = resp.text()
            .map_err(|e| format!("body text: {e:?}"))?;
        let answer_text_value = JsFuture::from(answer_text_promise).await
            .map_err(|e| format!("body await: {e:?}"))?;
        let answer_sdp = answer_text_value.as_string()
            .ok_or_else(|| "non-string SDP".to_string())?;

        let mut answer_init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
        answer_init.sdp(&answer_sdp);
        JsFuture::from(pc.set_remote_description(&answer_init)).await
            .map_err(|e| format!("set_remote_description: {e:?}"))?;

        Ok(WhipPublisher { pc, resource_url: location })
    }

    impl WhipPublisher {
        pub async fn close(self) {
            self.pc.close();
            if let Some(url) = self.resource_url {
                let mut init = web_sys::RequestInit::new();
                init.method("DELETE");
                if let Some(win) = web_sys::window() {
                    if let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &init) {
                        let _ = JsFuture::from(win.fetch_with_request(&req)).await;
                    }
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    pub struct WhipPublisher;
    pub async fn publish(_w: &str, _p: &str, _ls: &()) -> Result<WhipPublisher, String> {
        Err("WHIP only available on wasm32".into())
    }
    impl WhipPublisher {
        pub async fn close(self) {}
    }
}

pub use imp::*;
