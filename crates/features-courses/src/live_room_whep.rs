// crates/features-courses/src/live_room_whep.rs
//! WHEP (WebRTC HTTP Egress) client. Symmetric to WHIP but for receivers.

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        MediaStream, RtcConfiguration, RtcPeerConnection, RtcSdpType,
        RtcSessionDescriptionInit,
    };

    pub struct WhepViewer {
        pub pc: RtcPeerConnection,
        pub remote_stream: MediaStream,
        pub resource_url: Option<String>,
    }

    pub async fn view(
        whep_url: &str,
        viewer_jwt: &str,
    ) -> Result<WhepViewer, String> {
        let cfg = RtcConfiguration::new();
        let pc = RtcPeerConnection::new_with_configuration(&cfg)
            .map_err(|e| format!("RtcPeerConnection: {e:?}"))?;

        let remote_stream = MediaStream::new()
            .map_err(|e| format!("MediaStream::new: {e:?}"))?;

        let mut t_init_video = web_sys::RtcRtpTransceiverInit::new();
        t_init_video.direction(web_sys::RtcRtpTransceiverDirection::Recvonly);
        let _ = pc.add_transceiver_with_str_and_init("video", &t_init_video);
        let mut t_init_audio = web_sys::RtcRtpTransceiverInit::new();
        t_init_audio.direction(web_sys::RtcRtpTransceiverDirection::Recvonly);
        let _ = pc.add_transceiver_with_str_and_init("audio", &t_init_audio);

        let remote_stream_clone = remote_stream.clone();
        let on_track_cb = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::RtcTrackEvent)>::new(
            move |evt: web_sys::RtcTrackEvent| {
                let _ = remote_stream_clone.add_track(&evt.track());
            },
        );
        pc.set_ontrack(Some(on_track_cb.as_ref().unchecked_ref()));
        on_track_cb.forget();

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
            .map_err(|e| format!("set ct: {e:?}"))?;
        headers.set("Authorization", &format!("Bearer {viewer_jwt}"))
            .map_err(|e| format!("set authz: {e:?}"))?;
        init.headers(&headers);
        let req = web_sys::Request::new_with_str_and_init(whep_url, &init)
            .map_err(|e| format!("Request: {e:?}"))?;
        let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
        let resp_value = JsFuture::from(win.fetch_with_request(&req)).await
            .map_err(|e| format!("fetch: {e:?}"))?;
        let resp: web_sys::Response = resp_value.dyn_into()
            .map_err(|_| "response cast".to_string())?;
        if !resp.ok() {
            return Err(format!("WHEP returned {}", resp.status()));
        }
        let location = resp.headers().get("Location").ok().flatten();
        let answer_promise = resp.text().map_err(|e| format!("body text: {e:?}"))?;
        let answer_value = JsFuture::from(answer_promise).await
            .map_err(|e| format!("body await: {e:?}"))?;
        let answer_sdp = answer_value.as_string().ok_or_else(|| "non-string SDP".to_string())?;
        let mut answer_init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
        answer_init.sdp(&answer_sdp);
        JsFuture::from(pc.set_remote_description(&answer_init)).await
            .map_err(|e| format!("set_remote_description: {e:?}"))?;

        Ok(WhepViewer { pc, remote_stream, resource_url: location })
    }

    impl WhepViewer {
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
    pub struct WhepViewer;
    pub async fn view(_url: &str, _jwt: &str) -> Result<WhepViewer, String> {
        Err("WHEP only available on wasm32".into())
    }
    impl WhepViewer {
        pub async fn close(self) {}
    }
}

pub use imp::*;
