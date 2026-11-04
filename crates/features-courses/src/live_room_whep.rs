// crates/features-courses/src/live_room_whep.rs
//! WHEP (WebRTC HTTP Egress) client. Symmetric to WHIP but for receivers.

/// WHEP reuses the WHIP module's ICE registry so a single `set_ice_servers`
/// call configures both publish and view peers. Re-export the type + setter for
/// ergonomic call sites (`live_room_whep::set_ice_servers(...)`).
pub use crate::live_room_whip::{describe_media_fetch_failure, set_ice_servers, IceServerConfig};

/// The ICE servers the backend issued for the live session currently on screen,
/// handed down by the route shell as a Dioxus context value.
///
/// `LiveRoomShell` sits between the route and `LiveRoomView` and forwards only
/// the media props it already knew about, so the list travels as context rather
/// than a prop chain. An empty list means "nothing configured": every peer keeps
/// the STUN-only defaults it used before.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionIceServers(pub Vec<IceServerConfig>);

/// The ICE list a viewer peer is actually built with: the explicit per-call
/// list when one was handed down, otherwise the browser-wide registry. An empty
/// result means the hard-coded public STUN fallback.
pub fn effective_ice_servers(explicit: &[IceServerConfig]) -> Vec<IceServerConfig> {
    if explicit.is_empty() {
        crate::live_room_whip::current_ice_servers()
    } else {
        explicit.to_vec()
    }
}

/// Whether a viewer peer built from `explicit` can use a TURN relay. A relay
/// candidate needs an allocation round trip to a third-party server before its
/// first connectivity check, so such a viewer is given longer to find a working
/// ICE path before it gives up on WebRTC.
pub fn relay_configured(explicit: &[IceServerConfig]) -> bool {
    effective_ice_servers(explicit)
        .iter()
        .flat_map(|server| server.urls.iter())
        .any(|url| {
            let url = url.trim().to_ascii_lowercase();
            url.starts_with("turn:") || url.starts_with("turns:")
        })
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        MediaStream, RtcConfiguration, RtcIceServer, RtcPeerConnection, RtcSdpType,
        RtcSessionDescriptionInit,
    };

    /// Public STUN servers used for ICE candidate gathering so media can
    /// traverse common NATs. TURN relays (for symmetric NATs) come later;
    /// extend this list when they land.
    const STUN_URLS: &[&str] = &[
        "stun:stun.l.google.com:19302",
        "stun:stun1.l.google.com:19302",
    ];

    /// Build an `RtcConfiguration` from the ICE servers this peer should use.
    ///
    /// Preference order: the explicit per-call list (threaded down from the
    /// join response), then the browser-wide registry installed by
    /// `live_room_whip::set_ice_servers`, then the hard-coded public STUN
    /// fallback in `STUN_URLS`. An empty list therefore behaves exactly as it
    /// did before the list was threaded through.
    fn rtc_config_with_ice(
        explicit: &[crate::live_room_whip::IceServerConfig],
    ) -> RtcConfiguration {
        let cfg = RtcConfiguration::new();
        let servers = js_sys::Array::new();

        let installed = super::effective_ice_servers(explicit);
        if installed.is_empty() {
            let urls = js_sys::Array::new();
            for u in STUN_URLS {
                urls.push(&wasm_bindgen::JsValue::from_str(u));
            }
            let ice_server = RtcIceServer::new();
            ice_server.set_urls(&urls);
            servers.push(&ice_server);
        } else {
            for entry in &installed {
                let urls = js_sys::Array::new();
                for u in &entry.urls {
                    urls.push(&wasm_bindgen::JsValue::from_str(u));
                }
                let ice_server = RtcIceServer::new();
                ice_server.set_urls(&urls);
                if let Some(user) = &entry.username {
                    ice_server.set_username(user);
                }
                if let Some(cred) = &entry.credential {
                    ice_server.set_credential(cred);
                }
                servers.push(&ice_server);
            }
        }
        cfg.set_ice_servers(&servers);
        cfg
    }

    /// Whether `whep_url` has a publisher right now, checked WITHOUT gathering
    /// ICE candidates (so no TURN relay is allocated): a candidate-free offer is
    /// posted and the reader session MediaMTX creates for it is released at
    /// once. Pollers that wait for a stream to appear (the screen share) use
    /// this so the full, relay-capable subscription -- which now gathers
    /// candidates before posting -- only runs when there is something to
    /// watch. Any answer other than 201 counts as "not available".
    pub async fn stream_available(whep_url: &str, viewer_jwt: &str) -> bool {
        let Ok(pc) = RtcPeerConnection::new() else {
            return false;
        };
        for kind in ["video", "audio"] {
            let init = web_sys::RtcRtpTransceiverInit::new();
            init.set_direction(web_sys::RtcRtpTransceiverDirection::Recvonly);
            let _ = pc.add_transceiver_with_str_and_init(kind, &init);
        }
        let authorization = crate::live_room_whip::basic_auth_header(viewer_jwt);
        let available = async {
            let offer: RtcSessionDescriptionInit =
                JsFuture::from(pc.create_offer()).await.ok()?.unchecked_into();
            JsFuture::from(pc.set_local_description(&offer)).await.ok()?;
            let sdp = pc.local_description()?.sdp();
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_body(&wasm_bindgen::JsValue::from_str(&sdp));
            let headers = web_sys::Headers::new().ok()?;
            headers.set("Content-Type", "application/sdp").ok()?;
            if let Some(auth) = authorization.as_deref() {
                headers.set("Authorization", auth).ok()?;
            }
            init.set_headers(&headers);
            let win = web_sys::window()?;
            let req = web_sys::Request::new_with_str_and_init(whep_url, &init).ok()?;
            let resp: web_sys::Response = JsFuture::from(win.fetch_with_request(&req))
                .await
                .ok()?
                .dyn_into()
                .ok()?;
            if resp.status() != 201 {
                return Some(false);
            }
            // Release the probe's reader session right away (authenticated,
            // or MediaMTX refuses the DELETE and keeps it until timeout).
            let location = resp.headers().get("Location").ok().flatten();
            if let Some(url) =
                location.and_then(|loc| crate::live_room_whip::resolve_resource_url(whep_url, &loc))
            {
                let del = web_sys::RequestInit::new();
                del.set_method("DELETE");
                if let Some(auth) = authorization.as_deref() {
                    if let Ok(h) = web_sys::Headers::new() {
                        if h.set("Authorization", auth).is_ok() {
                            del.set_headers(&h);
                        }
                    }
                }
                if let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &del) {
                    let _ = JsFuture::from(win.fetch_with_request(&req)).await;
                }
            }
            Some(true)
        }
        .await
        .unwrap_or(false);
        pc.close();
        available
    }

    pub struct WhepViewer {
        pub pc: RtcPeerConnection,
        pub remote_stream: MediaStream,
        pub resource_url: Option<String>,
        closed: bool,
    }

    /// Subscribe using only the browser-wide ICE registry (or the STUN
    /// fallback). Kept for call sites that have no session-scoped list on hand;
    /// prefer [`view_with_ice`] wherever the join response is reachable.
    pub async fn view(whep_url: &str, viewer_jwt: &str) -> Result<WhepViewer, String> {
        view_with_ice(whep_url, viewer_jwt, &[]).await
    }

    /// Subscribe with the ICE servers the backend issued for this session.
    /// An empty `ice_servers` falls back to the registry / STUN defaults.
    pub async fn view_with_ice(
        whep_url: &str,
        viewer_jwt: &str,
        ice_servers: &[crate::live_room_whip::IceServerConfig],
    ) -> Result<WhepViewer, String> {
        let cfg = rtc_config_with_ice(ice_servers);
        let pc = RtcPeerConnection::new_with_configuration(&cfg)
            .map_err(|e| format!("RtcPeerConnection: {e:?}"))?;

        let remote_stream = MediaStream::new().map_err(|e| format!("MediaStream::new: {e:?}"))?;

        let t_init_video = web_sys::RtcRtpTransceiverInit::new();
        t_init_video.set_direction(web_sys::RtcRtpTransceiverDirection::Recvonly);
        let _ = pc.add_transceiver_with_str_and_init("video", &t_init_video);
        let t_init_audio = web_sys::RtcRtpTransceiverInit::new();
        t_init_audio.set_direction(web_sys::RtcRtpTransceiverDirection::Recvonly);
        let _ = pc.add_transceiver_with_str_and_init("audio", &t_init_audio);

        // `Clone::clone`, NOT `remote_stream.clone()`.
        //
        // `web_sys::MediaStream` carries a derived `Clone` impl (a handle copy)
        // AND an inherent `clone()` binding for the JS `MediaStream.clone()`
        // method, and Rust resolves the inherent method first. So the obvious
        // spelling builds a brand-new MediaStream instead of a second handle to
        // this one — the closure below then filled that throwaway object while
        // `remote_stream`, which is what gets stored in the viewer and wired to
        // the `<video>` element, never received a single track.
        //
        // The failure was silent and looked like a server problem: ICE
        // connected, DTLS completed, `getStats()` showed video bytes arriving
        // and frames decoding, MediaMTX logged `is reading from path ... 2
        // tracks (H264, Opus)` — and every student still watched a black
        // rectangle, because their element was bound to an empty stream.
        let remote_stream_for_cb = Clone::clone(&remote_stream);
        let on_track_cb = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::RtcTrackEvent)>::new(
            move |evt: web_sys::RtcTrackEvent| {
                // `MediaStream::add_track` returns unit; binding it read as if
                // a failure were being swallowed.
                remote_stream_for_cb.add_track(&evt.track());
            },
        );
        pc.set_ontrack(Some(on_track_cb.as_ref().unchecked_ref()));
        on_track_cb.forget();

        // From here on, ANY failure must close the peer connection: the
        // browser keeps an open RTCPeerConnection (and its ICE/DTLS machinery)
        // alive even after the Rust handle drops, so a failed negotiate would
        // otherwise leak one PC per retry — and `attach_student` retries up to
        // 4× per promoted student. Negotiate on a cloned handle and close the
        // original when the future resolves to an error.
        let pc_for_viewer = pc.clone();
        let result = async move {
            let offer = JsFuture::from(pc_for_viewer.create_offer())
                .await
                .map_err(|e| format!("create_offer: {e:?}"))?;
            // create_offer() resolves to an RTCSessionDescriptionInit *dictionary*
            // (a plain {type, sdp} object), not a class instance, so dyn_into()'s
            // instanceof check fails ("offer cast"). The value is known to be the
            // offer, so cast unchecked.
            let offer: RtcSessionDescriptionInit = offer.unchecked_into();
            JsFuture::from(pc_for_viewer.set_local_description(&offer))
                .await
                .map_err(|e| format!("set_local_description: {e:?}"))?;
            // Non-trickle WHEP: the offer must carry this viewer's (TURN relay)
            // candidates, or MediaMTX cannot reach a viewer on another network.
            crate::live_room_whip::await_ice_gathering(&pc_for_viewer).await;
            // Typed read of the local description (no Reflect.get fallback).
            let local_sdp = pc_for_viewer
                .local_description()
                .ok_or_else(|| "no local SDP".to_string())?
                .sdp();
            crate::live_room_whip::log_offer_candidates("live_room_whep", &local_sdp);

            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_body(&wasm_bindgen::JsValue::from_str(&local_sdp));
            let headers = web_sys::Headers::new().map_err(|e| format!("headers: {e:?}"))?;
            headers
                .set("Content-Type", "application/sdp")
                .map_err(|e| format!("set ct: {e:?}"))?;
            // Send the viewer JWT as HTTP Basic auth (empty user, password = JWT),
            // matching the WHIP publisher. MediaMTX forwards the Basic password
            // into the auth-callback `password` field, which the backend read path
            // accepts as a raw JWT. A `Bearer` header is NOT forwarded the same
            // way by MediaMTX, which left WHEP reads unauthenticated (403/401).
            use base64::Engine;
            let basic = base64::engine::general_purpose::STANDARD.encode(format!(":{viewer_jwt}"));
            headers
                .set("Authorization", &format!("Basic {basic}"))
                .map_err(|e| format!("set authz: {e:?}"))?;
            init.set_headers(&headers);
            let req = web_sys::Request::new_with_str_and_init(whep_url, &init)
                .map_err(|e| format!("Request: {e:?}"))?;
            let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
            let resp_value = JsFuture::from(win.fetch_with_request(&req))
                .await
                .map_err(|e| super::describe_media_fetch_failure(whep_url, &format!("{e:?}")))?;
            let resp: web_sys::Response = resp_value
                .dyn_into()
                .map_err(|_| "response cast".to_string())?;
            if !resp.ok() {
                return Err(format!("WHEP returned {}", resp.status()));
            }
            let location = resp.headers().get("Location").ok().flatten();
            let answer_promise = resp.text().map_err(|e| format!("body text: {e:?}"))?;
            let answer_value = JsFuture::from(answer_promise)
                .await
                .map_err(|e| format!("body await: {e:?}"))?;
            let answer_sdp = answer_value
                .as_string()
                .ok_or_else(|| "non-string SDP".to_string())?;
            let answer_init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
            answer_init.set_sdp(&answer_sdp);
            JsFuture::from(pc_for_viewer.set_remote_description(&answer_init))
                .await
                .map_err(|e| format!("set_remote_description: {e:?}"))?;

            Ok(WhepViewer {
                pc: pc_for_viewer,
                remote_stream,
                resource_url: location,
                closed: false,
            })
        }
        .await;
        if result.is_err() {
            pc.close();
        }
        result
    }

    impl WhepViewer {
        /// Mirror of `WhipPublisher::close`. Stops every track on the remote
        /// stream, closes the peer connection, and DELETEs the WHEP resource
        /// URL so the server frees the egress. Idempotent.
        pub async fn close(&mut self) -> Result<(), String> {
            if self.closed {
                return Ok(());
            }
            self.closed = true;

            // 1. Stop every remote track. The browser keeps the receiver
            // socket alive until the track itself is stopped, so closing the
            // PC is not enough on its own.
            let tracks = self.remote_stream.get_tracks();
            for i in 0..tracks.length() {
                if let Ok(track) = tracks.get(i).dyn_into::<web_sys::MediaStreamTrack>() {
                    track.stop();
                }
            }

            // 2. Close the peer connection.
            self.pc.close();

            // 3. Best-effort DELETE on the WHEP resource URL.
            if let Some(url) = self.resource_url.take() {
                let init = web_sys::RequestInit::new();
                init.set_method("DELETE");
                if let Some(win) = web_sys::window() {
                    if let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &init) {
                        let _ = JsFuture::from(win.fetch_with_request(&req)).await;
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for WhepViewer {
        /// Best-effort cleanup on Drop. Stops remote tracks and closes the
        /// PC synchronously, then spawns the async DELETE.
        fn drop(&mut self) {
            if self.closed {
                return;
            }
            self.closed = true;

            let tracks = self.remote_stream.get_tracks();
            for i in 0..tracks.length() {
                if let Ok(track) = tracks.get(i).dyn_into::<web_sys::MediaStreamTrack>() {
                    track.stop();
                }
            }
            self.pc.close();

            if let Some(url) = self.resource_url.take() {
                wasm_bindgen_futures::spawn_local(async move {
                    let init = web_sys::RequestInit::new();
                    init.set_method("DELETE");
                    if let Some(win) = web_sys::window() {
                        if let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &init) {
                            let _ = JsFuture::from(win.fetch_with_request(&req)).await;
                        }
                    }
                });
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    pub struct WhepViewer {
        key: String,
        element_id: String,
        closed: bool,
    }

    /// Subscribe with no session-scoped ICE list (STUN-only defaults inside the
    /// WebView). Prefer [`view_with_ice`] wherever the join response is
    /// reachable, so a configured TURN relay is actually used.
    pub async fn view(url: &str, jwt: &str) -> Result<WhepViewer, String> {
        view_with_ice(url, jwt, &[]).await
    }

    /// Subscribe with the ICE servers the backend issued for this session. The
    /// list is mapped into the bounded WebView-bridge shape; an empty list
    /// leaves the WebView on its STUN-only defaults.
    pub async fn view_with_ice(
        url: &str,
        jwt: &str,
        ice_servers: &[crate::live_room_whip::IceServerConfig],
    ) -> Result<WhepViewer, String> {
        let key = format!("viewer-{}", uuid::Uuid::new_v4());
        let element_id = "live-room-main-video".to_string();
        crate::live_room_native::view(crate::live_room_native::ViewRequest {
            key: key.clone(),
            url: url.to_string(),
            password: jwt.to_string(),
            element_id: element_id.clone(),
            ice_servers: crate::live_room_native::map_ice_servers(ice_servers),
        })
        .await?;
        Ok(WhepViewer {
            key,
            element_id,
            closed: false,
        })
    }

    impl WhepViewer {
        pub async fn close(&mut self) -> Result<(), String> {
            if self.closed {
                return Ok(());
            }
            self.closed = true;
            crate::live_room_native::stop_viewer(&self.key, Some(&self.element_id)).await
        }
    }
    // Native route/session lifecycle performs async close explicitly. The
    // shared WebView runtime's `close_all` is the route-drop safety net.
}

pub use imp::*;
