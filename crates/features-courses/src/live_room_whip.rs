// crates/features-courses/src/live_room_whip.rs
//! WHIP (WebRTC HTTP Ingest) client. Posts an SDP offer to MediaMTX,
//! receives an SDP answer, and streams local MediaStream tracks.
//!
//! Out-of-runtime errors return `Result<_, String>` for easy display.

/// One ICE server in the W3C RTCIceServer shape. Deserialized from the backend
/// go-live/join `ice_servers` field. `urls` is a list; creds are optional (TURN
/// long-term credentials).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct IceServerConfig {
    pub urls: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub credential: Option<String>,
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static ICE_SERVERS: std::cell::RefCell<Vec<IceServerConfig>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Install the ICE servers reported by the backend for the typed browser peer.
/// Native publish/view requests carry their bounded ICE list directly into the
/// WebView bridge, so the compatibility setter does not maintain native state.
/// If never called on web, `rtc_config_with_stun` uses its STUN default.
#[cfg(target_arch = "wasm32")]
pub fn set_ice_servers(servers: Vec<IceServerConfig>) {
    ICE_SERVERS.with(|s| *s.borrow_mut() = servers);
}
#[cfg(not(target_arch = "wasm32"))]
pub fn set_ice_servers(_servers: Vec<IceServerConfig>) {}

#[cfg(target_arch = "wasm32")]
pub fn current_ice_servers() -> Vec<IceServerConfig> {
    ICE_SERVERS.with(|s| s.borrow().clone())
}
#[cfg(not(target_arch = "wasm32"))]
pub fn current_ice_servers() -> Vec<IceServerConfig> {
    Vec::new()
}

/// The `Authorization` header value MediaMTX expects for a WHIP/WHEP request,
/// or `None` when no publish/viewer password was issued.
///
/// MediaMTX's `authMethod: http` hook runs for the session `DELETE` as well as
/// the initial `POST`, so every request against a WHIP/WHEP resource has to
/// carry this — a teardown without it is rejected and the server keeps the
/// stale session until its own timeout.
pub fn basic_auth_header(password: &str) -> Option<String> {
    use base64::Engine;
    if password.is_empty() {
        return None;
    }
    let token = base64::engine::general_purpose::STANDARD.encode(format!(":{password}"));
    Some(format!("Basic {token}"))
}

/// Resolve a WHIP/WHEP `Location` header against the URL the offer was POSTed
/// to, rejecting a cross-origin target.
///
/// The header is frequently a relative path (`/whip/session/abc`), and browsers
/// resolve a relative `Request` URL against the *document* base — the app
/// origin, not the media origin — so storing it verbatim points the teardown
/// DELETE at the wrong host. Mirrors `resolveLocation` in the native bridge
/// (`live_room_native.rs`), including its cross-origin rejection.
pub fn resolve_resource_url(post_url: &str, location: &str) -> Option<String> {
    let base = url::Url::parse(post_url).ok()?;
    let resolved = base.join(location).ok()?;
    if resolved.origin() != base.origin() {
        return None;
    }
    Some(resolved.to_string())
}

/// Explain a media-signalling fetch rejection in deployment terms.
///
/// Browsers collapse every network-level failure — unresolvable DNS,
/// refused connection, TLS handshake failure, blocked mixed content, CORS
/// rejection — into a single `TypeError: Failed to fetch`, which is
/// meaningless in the live-room error overlay (issue #39: the production
/// `live.elementors.guru` DNS record was missing and students only saw
/// that raw string). When the WHIP/WHEP POST dies before any HTTP
/// response arrives, the public media URL itself is the thing to check,
/// so name it and the usual culprits. Any other rejection keeps its raw
/// rendering.
pub fn describe_media_fetch_failure(signalling_url: &str, raw_error: &str) -> String {
    if raw_error.contains("Failed to fetch") || raw_error.contains("NetworkError") {
        format!(
            "media server not reachable at {signalling_url} (no HTTP response — \
             check the host's public DNS, HTTPS reachability, CORS allow-list, \
             and that the URL is not plain http:// on an https:// page)"
        )
    } else {
        format!("fetch: {raw_error}")
    }
}

// ---------------------------------------------------------------------------
// Simulcast encoding tiers (pure, target-independent so it is unit-testable)
// ---------------------------------------------------------------------------

/// One simulcast layer the publisher offers to the SFU. Pure data so the tier
/// table can be unit-tested on host without any `web_sys` plumbing.
///
/// `rid` is the RTP stream id the SFU keys the layer on; `scale` is
/// `scaleResolutionDownBy` (1 = full res, 2 = half, 4 = quarter); `max_bitrate`
/// is the per-layer cap in bits-per-second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimulcastTier {
    pub rid: &'static str,
    pub scale: f32,
    pub max_bitrate: u32,
}

/// The default 3-layer simulcast ladder used for the main camera track.
///
/// Ordered LOW→HIGH because the spec (and Chrome) expects `sendEncodings`
/// ordered from the lowest-quality layer to the highest. The rids `q`/`h`/`f`
/// (quarter / half / full) are the conventional libwebrtc names that MediaMTX
/// and most SFUs recognise. Bitrate caps are conservative so a teacher on a
/// modest uplink can still sustain all three layers:
///
///   * `q` — 1/4 resolution, 150 kbps  (thumbnail / poor-network viewers)
///   * `h` — 1/2 resolution, 500 kbps  (default for most viewers)
///   * `f` — full resolution, 1.5 Mbps (full-screen / good-network viewers)
pub fn simulcast_tiers() -> [SimulcastTier; 3] {
    [
        SimulcastTier {
            rid: "q",
            scale: 4.0,
            max_bitrate: 150_000,
        },
        SimulcastTier {
            rid: "h",
            scale: 2.0,
            max_bitrate: 500_000,
        },
        SimulcastTier {
            rid: "f",
            scale: 1.0,
            max_bitrate: 1_500_000,
        },
    ]
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        MediaStream, RtcConfiguration, RtcIceServer, RtcPeerConnection, RtcRtpEncodingParameters,
        RtcRtpTransceiverDirection, RtcRtpTransceiverInit, RtcSdpType, RtcSessionDescriptionInit,
    };

    /// Public STUN servers used for ICE candidate gathering so media can
    /// traverse common NATs. TURN relays (for symmetric NATs) come later;
    /// extend this list when they land.
    const STUN_URLS: &[&str] = &[
        "stun:stun.l.google.com:19302",
        "stun:stun1.l.google.com:19302",
    ];

    /// Build an `RtcConfiguration` populated with the public STUN servers in
    /// `STUN_URLS`. Each server's `urls` is a JS array of stun URLs.
    fn rtc_config_with_stun() -> RtcConfiguration {
        let cfg = RtcConfiguration::new();
        let servers = js_sys::Array::new();

        let installed = crate::live_room_whip::current_ice_servers();
        if installed.is_empty() {
            // Fallback: hard-coded public STUN (unchanged behavior).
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

    /// Whether this engine exposes `RTCPeerConnection.addTransceiver`, which we
    /// need to attach `sendEncodings` (simulcast) to the video sender. All
    /// evergreen browsers have it; the check keeps us safe on exotic / old
    /// webviews where only the legacy `addTrack` exists, in which case the
    /// caller publishes a single encoding.
    fn supports_add_transceiver(pc: &RtcPeerConnection) -> bool {
        js_sys::Reflect::has(pc, &JsValue::from_str("addTransceiver")).unwrap_or(false)
    }

    /// Build the JS `sendEncodings` array from the pure tier table. Each entry
    /// is an `RTCRtpEncodingParameters` with rid + scaleResolutionDownBy +
    /// maxBitrate + active=true. Kept here (wasm side) because it touches
    /// `web_sys`; the tier *values* live in the pure `simulcast_tiers()`.
    fn build_send_encodings() -> js_sys::Array {
        let arr = js_sys::Array::new();
        for tier in crate::live_room_whip::simulcast_tiers() {
            let enc = RtcRtpEncodingParameters::new();
            enc.set_rid(tier.rid);
            enc.set_scale_resolution_down_by(tier.scale);
            enc.set_max_bitrate(tier.max_bitrate);
            enc.set_active(true);
            arr.push(&enc);
        }
        arr
    }

    /// Add the camera/video `track` to `pc` as a **send-only simulcast
    /// transceiver** so the SFU (MediaMTX) can forward whichever spatial layer
    /// each viewer needs. Falls back to a plain single-encoding `addTrack` when
    /// `addTransceiver` is unavailable, so video always publishes.
    ///
    /// The transceiver is associated with `stream` (via `streams`) so the
    /// outgoing SDP carries the stream id, matching the previous `add_track`
    /// behaviour that the answer/WHEP side relies on.
    fn add_video_with_simulcast(
        pc: &RtcPeerConnection,
        track: &web_sys::MediaStreamTrack,
        stream: &MediaStream,
    ) {
        if !supports_add_transceiver(pc) {
            // Capability fallback: single encoding via the legacy path.
            pc.add_track_0(track, stream);
            return;
        }
        let init = RtcRtpTransceiverInit::new();
        // Publishers only send; never receive on this m-line.
        init.set_direction(RtcRtpTransceiverDirection::Sendonly);
        init.set_send_encodings(&build_send_encodings());
        let streams = js_sys::Array::new();
        streams.push(stream);
        init.set_streams(&streams);
        // `addTransceiver` does not throw for valid args; the typed binding
        // returns the transceiver, which we don't need to keep (the sender is
        // reachable later via `getSenders()` for replaceTrack).
        let _ = pc.add_transceiver_with_media_stream_track_and_init(track, &init);
    }

    /// `RequestInit` for a WHIP/WHEP resource teardown: `DELETE` plus the same
    /// `Authorization` header the POST carried, when there is one.
    pub(crate) fn delete_init(authorization: Option<&str>) -> web_sys::RequestInit {
        let init = web_sys::RequestInit::new();
        init.set_method("DELETE");
        if let Some(auth) = authorization {
            if let Ok(headers) = web_sys::Headers::new() {
                if headers.set("Authorization", auth).is_ok() {
                    init.set_headers(&headers);
                }
            }
        }
        init
    }

    pub struct WhipPublisher {
        pub pc: RtcPeerConnection,
        pub resource_url: Option<String>,
        /// `Authorization` header used for the WHIP POST, replayed on the
        /// teardown DELETE (MediaMTX authenticates that request too).
        authorization: Option<String>,
        closed: bool,
    }

    /// How long a publisher gets from WHIP 201 to a connected peer. MediaMTX
    /// abandons an unconnected session after its own 10 s handshake timeout,
    /// and a TURN allocation plus DTLS normally completes in 1-3 s.
    const PUBLISH_CONNECT_TIMEOUT_MS: u32 = 15_000;
    /// Once connected, how long RTP gets to start leaving the browser.
    const PUBLISH_MEDIA_TIMEOUT_MS: u32 = 4_000;

    /// A string state property of the peer connection (`connectionState`,
    /// `iceConnectionState`), read directly so no extra web-sys enum features
    /// are needed.
    fn pc_state(pc: &RtcPeerConnection, key: &str) -> String {
        js_sys::Reflect::get(pc.as_ref(), &JsValue::from_str(key))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default()
    }

    /// Upper bound on ICE candidate gathering before an offer is posted.
    const ICE_GATHER_TIMEOUT_MS: u32 = 5_000;

    /// WHIP and WHEP here are non-trickle (no PATCH), so the offer itself has
    /// to carry this browser's candidates. Posted straight after
    /// setLocalDescription it carried none: MediaMTX then never learns a remote
    /// peer's TURN relay candidate, cannot send connectivity checks toward it,
    /// and behind carrier-grade NAT those checks are what opens the media path.
    /// Waits for gathering to complete, bounded; if a slow server is still
    /// being tried, the offer goes out with what has been gathered so far.
    pub async fn await_ice_gathering(pc: &RtcPeerConnection) {
        let mut waited = 0;
        while pc_state(pc, "iceGatheringState") != "complete" && waited < ICE_GATHER_TIMEOUT_MS {
            gloo_timers::future::TimeoutFuture::new(100).await;
            waited += 100;
        }
    }

    /// Console summary of the candidates an offer carries.
    pub fn log_offer_candidates(label: &str, sdp: &str) {
        let candidates = sdp.lines().filter(|l| l.starts_with("a=candidate:")).count();
        let relay = sdp.lines().any(|l| l.starts_with("a=candidate:") && l.contains(" typ relay"));
        web_sys::console::info_1(
            &format!(
                "[{label}] offer carries {candidates} ICE candidate(s){}",
                if relay { ", including a TURN relay" } else { "" }
            )
            .into(),
        );
    }

    /// Resolve once the peer connection is `connected` (ICE + DTLS) and, for a
    /// publisher with video, RTP packets are actually being sent. A path that
    /// never connects can sit in `new`/`checking` indefinitely (no candidate
    /// pair ever answers), so the wait is bounded.
    async fn verify_media_flowing(pc: &RtcPeerConnection) -> Result<(), String> {
        let mut waited = 0;
        loop {
            let connection = pc_state(pc, "connectionState");
            let ice = pc_state(pc, "iceConnectionState");
            if connection == "connected" {
                break;
            }
            if connection == "failed" || ice == "failed" {
                return Err("media connection failed: no usable network path to the media \
                     server. A TURN relay is required when publishing from another network."
                    .to_string());
            }
            if connection == "closed" {
                return Err("media connection closed before it connected".to_string());
            }
            if waited >= PUBLISH_CONNECT_TIMEOUT_MS {
                return Err(format!(
                    "the media connection did not come up within {} s (ICE state {ice}): \
                     signalling reached the media server but there is no usable network \
                     path for the video. A TURN relay is required when publishing from \
                     another network.",
                    PUBLISH_CONNECT_TIMEOUT_MS / 1000
                ));
            }
            gloo_timers::future::TimeoutFuture::new(250).await;
            waited += 250;
        }
        log_selected_pair(pc).await;

        let mut waited = 0;
        loop {
            let report = crate::live_room_stats::publisher_video_report(pc).await;
            if !report.has_video_track || report.packets_sent > 0.0 {
                web_sys::console::info_1(
                    &format!(
                        "[live_room_whip] publishing: {} RTP packets sent so far",
                        report.packets_sent
                    )
                    .into(),
                );
                return Ok(());
            }
            if waited >= PUBLISH_MEDIA_TIMEOUT_MS {
                return Err(format!(
                    "connected, but no video packets were sent within {} s ({})",
                    PUBLISH_MEDIA_TIMEOUT_MS / 1000,
                    report.verdict()
                ));
            }
            gloo_timers::future::TimeoutFuture::new(250).await;
            waited += 250;
        }
    }

    /// Log the candidate pair the connected publisher uses (candidate types and
    /// protocols only), so a relayed path is distinguishable from a direct one.
    async fn log_selected_pair(pc: &RtcPeerConnection) {
        let Ok(report) = JsFuture::from(pc.get_stats()).await else {
            return;
        };
        let report: js_sys::Map = report.unchecked_into();
        let field = |v: &JsValue, k: &str| {
            js_sys::Reflect::get(v, &JsValue::from_str(k))
                .ok()
                .and_then(|x| x.as_string())
                .unwrap_or_default()
        };
        let mut pair: Option<JsValue> = None;
        report.for_each(&mut |value, _| {
            let nominated = js_sys::Reflect::get(&value, &JsValue::from_str("nominated"))
                .ok()
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            if pair.is_none()
                && field(&value, "type") == "candidate-pair"
                && field(&value, "state") == "succeeded"
                && nominated
            {
                pair = Some(value);
            }
        });
        let Some(pair) = pair else {
            return;
        };
        let describe = |id_key: &str| {
            let candidate = report.get(&JsValue::from_str(&field(&pair, id_key)));
            let relay = field(&candidate, "relayProtocol");
            format!(
                "{}/{}{}",
                field(&candidate, "candidateType"),
                field(&candidate, "protocol"),
                if relay.is_empty() { String::new() } else { format!(" (relay over {relay})") }
            )
        };
        web_sys::console::info_1(
            &format!(
                "[live_room_whip] media connected: local {} -> remote {}",
                describe("localCandidateId"),
                describe("remoteCandidateId")
            )
            .into(),
        );
    }

    pub async fn publish(
        whip_url: &str,
        password: &str,
        local_stream: &MediaStream,
    ) -> Result<WhipPublisher, String> {
        let cfg = rtc_config_with_stun();
        let pc = RtcPeerConnection::new_with_configuration(&cfg)
            .map_err(|e| format!("RtcPeerConnection: {e:?}"))?;
        let tracks = local_stream.get_tracks();
        for i in 0..tracks.length() {
            let track = tracks.get(i);
            let track: web_sys::MediaStreamTrack =
                track.dyn_into().map_err(|_| "track cast".to_string())?;
            // Video → publish as a simulcast transceiver (multiple spatial
            // layers the SFU can forward selectively). Audio (and any future
            // non-video kind) → plain add_track, which is what it has always
            // been. `add_video_with_simulcast` falls back to add_track_0 when
            // the browser/SFU can't take send_encodings, so video always flows.
            if track.kind() == "video" {
                add_video_with_simulcast(&pc, &track, local_stream);
            } else {
                pc.add_track_0(&track, local_stream);
            }
        }

        // Negotiate on a cloned handle and close the original when the
        // future resolves to an error: the browser keeps an open
        // RTCPeerConnection (with every local track still attached) alive
        // even after the Rust handle drops, so a failed publish would
        // otherwise leak one PC — and its camera/mic tracks — per attempt.
        let pc_for_publisher = pc.clone();
        let result = async move {
            let offer = JsFuture::from(pc_for_publisher.create_offer())
                .await
                .map_err(|e| format!("create_offer: {e:?}"))?;
            // create_offer() resolves to an RTCSessionDescriptionInit *dictionary*
            // (a plain {type, sdp} object), not a class instance, so dyn_into()'s
            // instanceof check fails ("offer cast"). The value is known to be the
            // offer, so cast unchecked.
            let offer: RtcSessionDescriptionInit = offer.unchecked_into();
            JsFuture::from(pc_for_publisher.set_local_description(&offer))
                .await
                .map_err(|e| format!("set_local_description: {e:?}"))?;
            await_ice_gathering(&pc_for_publisher).await;
            // Typed read of the local description (per design Q1-C / typed SDP
            // section). `pc.local_description()` returns `Option<RtcSessionDescription>`
            // and `.sdp()` is a typed accessor — no Reflect.get fallback needed.
            let local_sdp = pc_for_publisher
                .local_description()
                .ok_or_else(|| "no local SDP".to_string())?
                .sdp();
            log_offer_candidates("live_room_whip", &local_sdp);

            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_body(&wasm_bindgen::JsValue::from_str(&local_sdp));
            let headers = web_sys::Headers::new().map_err(|e| format!("headers: {e:?}"))?;
            headers
                .set("Content-Type", "application/sdp")
                .map_err(|e| format!("set Content-Type: {e:?}"))?;
            let authorization = super::basic_auth_header(password);
            if let Some(auth) = authorization.as_deref() {
                headers
                    .set("Authorization", auth)
                    .map_err(|e| format!("set Authorization: {e:?}"))?;
            }
            init.set_headers(&headers);
            let req = web_sys::Request::new_with_str_and_init(whip_url, &init)
                .map_err(|e| format!("Request: {e:?}"))?;
            let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
            let resp_value = JsFuture::from(win.fetch_with_request(&req))
                .await
                .map_err(|e| super::describe_media_fetch_failure(whip_url, &format!("{e:?}")))?;
            let resp: web_sys::Response = resp_value
                .dyn_into()
                .map_err(|_| "response cast".to_string())?;
            if !resp.ok() {
                return Err(format!("WHIP returned {}", resp.status()));
            }
            // Resolve the (often relative) Location against the POST URL, and
            // drop a cross-origin target: a bare relative path would otherwise
            // resolve against the app origin when the DELETE is issued.
            let location = resp
                .headers()
                .get("Location")
                .ok()
                .flatten()
                .and_then(|loc| super::resolve_resource_url(whip_url, &loc));
            let answer_text_promise = resp.text().map_err(|e| format!("body text: {e:?}"))?;
            let answer_text_value = JsFuture::from(answer_text_promise)
                .await
                .map_err(|e| format!("body await: {e:?}"))?;
            let answer_sdp = answer_text_value
                .as_string()
                .ok_or_else(|| "non-string SDP".to_string())?;

            let answer_init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
            answer_init.set_sdp(&answer_sdp);
            JsFuture::from(pc_for_publisher.set_remote_description(&answer_init))
                .await
                .map_err(|e| format!("set_remote_description: {e:?}"))?;

            let mut publisher = WhipPublisher {
                pc: pc_for_publisher,
                resource_url: location,
                authorization,
                closed: false,
            };
            // WHIP 201 only means MediaMTX accepted the offer. Nothing is
            // published until ICE + DTLS connect, and a publisher with no
            // usable network path (another network, no TURN relay) never gets
            // there: MediaMTX drops the session at its handshake timeout and
            // every student's WHEP gets 404. So this is a successful publish
            // only once the connection is up and RTP is leaving the browser;
            // otherwise free the server-side session now and say why.
            web_sys::console::info_1(
                &format!(
                    "[live_room_whip] WHIP {} for {whip_url}; waiting for the media connection",
                    resp.status()
                )
                .into(),
            );
            if let Err(e) = verify_media_flowing(&publisher.pc).await {
                web_sys::console::warn_1(
                    &format!("[live_room_whip] publish failed after WHIP signalling: {e}").into(),
                );
                let _ = publisher.close().await;
                return Err(e);
            }
            Ok(publisher)
        }
        .await;
        if result.is_err() {
            pc.close();
        }
        result
    }

    impl WhipPublisher {
        /// Swap the outbound **video** track without renegotiating SDP.
        ///
        /// Finds the `RtcRtpSender` currently carrying a video track and calls
        /// `replaceTrack(newTrack)`. This is how in-call camera switching (and
        /// background-FX toggling, which produces a fresh canvas track) avoids
        /// a full WHIP re-publish: the transceiver / SSRC stays put, only the
        /// source changes. Returns `Err` when there is no video sender yet.
        ///
        /// The old track is intentionally NOT stopped here: when switching FX
        /// on/off the caller may want to keep the raw camera track alive to
        /// switch back to. Device switching stops the prior track at the call
        /// site after the swap succeeds.
        pub async fn replace_video_track(
            &self,
            track: &web_sys::MediaStreamTrack,
        ) -> Result<(), String> {
            let sender = self
                .video_sender()
                .ok_or_else(|| "no video sender on this publisher".to_string())?;
            JsFuture::from(sender.replace_track(Some(track)))
                .await
                .map_err(|e| format!("replace_track: {e:?}"))?;
            Ok(())
        }

        /// The `RtcRtpSender` whose current track is a video track, if any.
        /// Walks `getSenders()` and matches on `track.kind() == "video"`.
        fn video_sender(&self) -> Option<web_sys::RtcRtpSender> {
            let senders = self.pc.get_senders();
            for i in 0..senders.length() {
                if let Ok(sender) = senders.get(i).dyn_into::<web_sys::RtcRtpSender>() {
                    if let Some(track) = sender.track() {
                        if track.kind() == "video" {
                            return Some(sender);
                        }
                    }
                }
            }
            None
        }

        /// Poll the underlying peer connection's `getStats()` and reduce it to
        /// a coarse `NetQuality`. Thin accessor so the broadcast view can show
        /// a publisher-side network-quality badge without reaching into `pc`.
        pub async fn network_quality(&self) -> crate::live_room_stats::NetQuality {
            crate::live_room_stats::probe(&self.pc).await
        }

        /// Release every resource owned by this publisher:
        ///
        ///   1. Stop every local `MediaStreamTrack` so the browser releases
        ///      the camera / microphone indicator.
        ///   2. `RTCPeerConnection.close()` so the ICE / DTLS stack tears down.
        ///   3. `DELETE resource_url` so the WHIP server frees the session.
        ///
        /// Idempotent — second call is a no-op. Errors during DELETE are
        /// downgraded to `Ok(())` because there is nothing meaningful the
        /// caller can do (we have already released the local resources).
        pub async fn close(&mut self) -> Result<(), String> {
            if self.closed {
                return Ok(());
            }
            self.closed = true;

            // 1. Stop every track attached to this peer connection. We walk
            // the senders because the `MediaStream` is not stored on the
            // publisher; senders are the canonical handle the PC exposes.
            let senders = self.pc.get_senders();
            for i in 0..senders.length() {
                let sender_val = senders.get(i);
                if let Ok(sender) = sender_val.dyn_into::<web_sys::RtcRtpSender>() {
                    if let Some(track) = sender.track() {
                        track.stop();
                    }
                }
            }

            // 2. Close the peer connection.
            self.pc.close();

            // 3. Best-effort DELETE on the WHIP resource URL, carrying the same
            // Basic credential as the POST (MediaMTX authenticates it too).
            if let Some(url) = self.resource_url.take() {
                let init = delete_init(self.authorization.as_deref());
                if let Some(win) = web_sys::window() {
                    if let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &init) {
                        let _ = JsFuture::from(win.fetch_with_request(&req)).await;
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for WhipPublisher {
        /// Best-effort cleanup on Drop. Stops local tracks and closes the PC
        /// synchronously, then spawns the async DELETE so the server learns
        /// about the close. The spawned task is not awaited — if the page is
        /// closing the browser will cancel it, which is fine: the local
        /// resources are already released.
        fn drop(&mut self) {
            if self.closed {
                return;
            }
            self.closed = true;

            // Stop tracks + close PC inline.
            let senders = self.pc.get_senders();
            for i in 0..senders.length() {
                let sender_val = senders.get(i);
                if let Ok(sender) = sender_val.dyn_into::<web_sys::RtcRtpSender>() {
                    if let Some(track) = sender.track() {
                        track.stop();
                    }
                }
            }
            self.pc.close();

            // Best-effort DELETE in a detached task.
            if let Some(url) = self.resource_url.take() {
                let authorization = self.authorization.take();
                wasm_bindgen_futures::spawn_local(async move {
                    let init = delete_init(authorization.as_deref());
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
    pub struct WhipPublisher {
        key: String,
        element_id: Option<String>,
        closed: bool,
    }

    impl WhipPublisher {
        pub(crate) fn native(key: impl Into<String>, element_id: Option<String>) -> Self {
            Self {
                key: key.into(),
                element_id,
                closed: false,
            }
        }
    }

    pub async fn publish(_w: &str, _p: &str, _ls: &()) -> Result<WhipPublisher, String> {
        Err("native WHIP requires a WebView-owned media stream".into())
    }
    impl WhipPublisher {
        pub async fn close(&mut self) -> Result<(), String> {
            if self.closed {
                return Ok(());
            }
            self.closed = true;
            crate::live_room_native::stop_publisher(&self.key, self.element_id.as_deref()).await
        }
        pub async fn replace_video_track(&self, _track: &()) -> Result<(), String> {
            Err("use the native camera-switch bridge with a device id".into())
        }
        pub async fn network_quality(&self) -> crate::live_room_stats::NetQuality {
            crate::live_room_native::publisher_quality(&self.key).await
        }
    }
    // Async resource teardown is performed explicitly by room/session
    // lifecycle code; `live_room_native::close_all` is the route-drop safety
    // net because Rust Drop cannot await the WebView cleanup response.
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulcast_ladder_is_three_layers_low_to_high() {
        let tiers = simulcast_tiers();
        assert_eq!(tiers.len(), 3);
        // rids match the conventional libwebrtc quarter/half/full names.
        assert_eq!(tiers[0].rid, "q");
        assert_eq!(tiers[1].rid, "h");
        assert_eq!(tiers[2].rid, "f");
    }

    #[test]
    fn simulcast_scale_decreases_as_quality_increases() {
        let tiers = simulcast_tiers();
        // scaleResolutionDownBy must shrink monotonically toward 1.0 (full res)
        // as we go from the lowest to the highest layer.
        assert!(tiers[0].scale > tiers[1].scale);
        assert!(tiers[1].scale > tiers[2].scale);
        assert_eq!(tiers[2].scale, 1.0, "top layer must be full resolution");
    }

    #[test]
    fn simulcast_bitrate_increases_with_quality() {
        let tiers = simulcast_tiers();
        // Bitrate caps grow with resolution so the SFU has a meaningful ladder.
        assert!(tiers[0].max_bitrate < tiers[1].max_bitrate);
        assert!(tiers[1].max_bitrate < tiers[2].max_bitrate);
    }

    #[test]
    fn simulcast_rids_are_unique() {
        let tiers = simulcast_tiers();
        for i in 0..tiers.len() {
            for j in (i + 1)..tiers.len() {
                assert_ne!(tiers[i].rid, tiers[j].rid, "rids must be distinct");
            }
        }
    }

    #[test]
    fn basic_auth_header_encodes_an_empty_username() {
        // MediaMTX expects `:<password>` base64-encoded, matching the POST.
        assert_eq!(
            basic_auth_header("s3cret").as_deref(),
            Some("Basic OnMzY3JldA==")
        );
    }

    #[test]
    fn basic_auth_header_is_none_without_a_password() {
        assert!(basic_auth_header("").is_none());
    }

    #[test]
    fn resolve_resource_url_joins_a_relative_location() {
        let resolved = resolve_resource_url(
            "https://live.example.test/aula/t/c/s/whip",
            "/aula/t/c/s/whip/session/abc",
        );
        assert_eq!(
            resolved.as_deref(),
            Some("https://live.example.test/aula/t/c/s/whip/session/abc")
        );
    }

    #[test]
    fn resolve_resource_url_keeps_a_same_origin_absolute_location() {
        let resolved = resolve_resource_url(
            "https://live.example.test/whip",
            "https://live.example.test/whip/session/abc",
        );
        assert_eq!(
            resolved.as_deref(),
            Some("https://live.example.test/whip/session/abc")
        );
    }

    #[test]
    fn resolve_resource_url_rejects_a_cross_origin_location() {
        // The teardown must never be aimed at another host.
        let resolved = resolve_resource_url(
            "https://live.example.test/whip",
            "https://attacker.example/whip/session/abc",
        );
        assert!(resolved.is_none());
    }

    #[test]
    fn resolve_resource_url_rejects_an_unparseable_post_url() {
        assert!(resolve_resource_url("not a url", "/session/abc").is_none());
    }

    #[test]
    fn fetch_failure_names_the_signalling_url_and_checks() {
        // The exact rendering browsers produce for NXDOMAIN / refused
        // connection / TLS failure / CORS rejection (issue #39).
        let msg = describe_media_fetch_failure(
            "https://live.example.test/tenant/course/session/whep",
            r#"JsValue("TypeError: Failed to fetch")"#,
        );
        assert!(msg.contains("https://live.example.test/tenant/course/session/whep"));
        assert!(msg.contains("DNS"));
        assert!(msg.contains("CORS"));
        assert!(!msg.contains("TypeError"));
    }

    #[test]
    fn fetch_failure_passes_through_unknown_rejections() {
        let msg = describe_media_fetch_failure(
            "https://live.example.test/x/whep",
            r#"JsValue("some other failure")"#,
        );
        assert_eq!(msg, r#"fetch: JsValue("some other failure")"#);
    }

    #[test]
    fn fetch_failure_catches_networkerror_wording() {
        let msg = describe_media_fetch_failure(
            "https://live.example.test/x/whip",
            r#"JsValue("NetworkError when attempting to fetch resource.")"#,
        );
        assert!(msg.contains("media server not reachable"));
        assert!(msg.contains("https://live.example.test/x/whip"));
    }
}
