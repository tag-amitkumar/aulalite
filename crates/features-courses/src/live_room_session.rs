// crates/features-courses/src/live_room_session.rs
//! `LiveRoomSession` — owning aggregate for the per-route live-room
//! resources (WebSocket, WHIP publisher, WHEP viewer for the teacher feed,
//! and a map of WHEP viewers for promoted students).
//!
//! Wiring this aggregate into the route is the load-bearing step that stops
//! the live-room from leaking RTC peer connections, media tracks, and
//! WebSockets on every Go-Live and every route exit. The current screens
//! manage these connections individually inside `use_signal` / `use_effect`
//! and never release them.
//!
//! This module ships the aggregate. Tasks 18 / 19 / 20 wire it into the
//! socket, WHIP / WHEP clients, and the broadcast / view routes.
//!
//! The connection-bearing fields (`socket`, `publisher`, `viewer`,
//! `students`) only exist on `target_arch = "wasm32"` because the
//! underlying types are wasm-only. The lifecycle surface (`new`, `close`,
//! the `closed` flag, the `build_ws_url` helper, the `Drop` impl) compiles
//! on both targets so unit tests can run on host.

use crate::api::ApiContext;
#[cfg(target_arch = "wasm32")]
use std::collections::HashMap;
use uuid::Uuid;

/// Minimal config the session needs to operate. Carries the session id,
/// the API origin (used to build the WebSocket URL), and the current
/// access token. Kept small so the host-side tests can construct one
/// without pulling in dioxus / wasm types.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionConfig {
    pub session_id: String,
    pub api_origin: String,
    pub access_token: String,
    pub viewer_jwt: Option<String>,
}

/// Transport for `go_live`. Mirrors the server-side `transport_mode`
/// string but as a typed enum so the call sites cannot misspell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    WebRtc,
    Hls,
}

impl TransportMode {
    pub fn as_wire(&self) -> &'static str {
        match self {
            TransportMode::WebRtc => "webrtc",
            TransportMode::Hls => "hls",
        }
    }
}

/// Build the WebSocket URL the client uses to connect to the live room.
/// Pure function — no I/O — so it is unit-testable on host.
///
/// Percent-encodes the access token so that JWTs containing `+`, `/`,
/// or `=` survive the URL boundary intact. The server (after the
/// auth-middleware change in the design doc) decodes the value with
/// `percent_encoding::percent_decode_str`.
pub fn build_ws_url(api_origin: &str, session_id: &str, access_token: &str) -> String {
    let scheme = if api_origin.starts_with("https") {
        "wss"
    } else {
        "ws"
    };
    let host = api_origin
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    format!(
        "{scheme}://{host}/v1/sessions/{session_id}/socket?access_token={}",
        urlencoding::encode(access_token)
    )
}

pub fn whep_url_for_path(api_origin: &str, path: &str) -> String {
    format!(
        "{}/{}/whep",
        api_origin.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

// ---------------------------------------------------------------------------
// LiveRoomSession
// ---------------------------------------------------------------------------

/// Aggregate owning the per-route live-room resources.
///
/// Methods that touch real connections are stubs on non-wasm because the
/// underlying `LiveRoomSocket`, `WhipPublisher`, and `WhepViewer` types are
/// wasm-only. The `close` / `Drop` / `closed`-flag surface is uniform.
pub struct LiveRoomSession {
    config: SessionConfig,
    api: ApiContext,
    #[cfg(target_arch = "wasm32")]
    socket: Option<crate::live_room_socket::conn::LiveRoomSocket>,
    #[cfg(target_arch = "wasm32")]
    publisher: Option<crate::live_room_whip::WhipPublisher>,
    #[cfg(target_arch = "wasm32")]
    screen_publisher: Option<crate::live_room_whip::WhipPublisher>,
    /// Student-side view of the teacher feed.
    #[cfg(target_arch = "wasm32")]
    viewer: Option<crate::live_room_whep::WhepViewer>,
    #[cfg(target_arch = "wasm32")]
    screen_viewer: Option<crate::live_room_whep::WhepViewer>,
    /// Promoted-student viewers, keyed by student user id.
    #[cfg(target_arch = "wasm32")]
    students: HashMap<Uuid, crate::live_room_whep::WhepViewer>,
    closed: bool,
}

impl LiveRoomSession {
    pub fn new(config: SessionConfig, api: ApiContext) -> Self {
        Self {
            config,
            api,
            #[cfg(target_arch = "wasm32")]
            socket: None,
            #[cfg(target_arch = "wasm32")]
            publisher: None,
            #[cfg(target_arch = "wasm32")]
            screen_publisher: None,
            #[cfg(target_arch = "wasm32")]
            viewer: None,
            #[cfg(target_arch = "wasm32")]
            screen_viewer: None,
            #[cfg(target_arch = "wasm32")]
            students: HashMap::new(),
            closed: false,
        }
    }

    pub fn config(&self) -> &SessionConfig {
        &self.config
    }

    pub fn api(&self) -> &ApiContext {
        &self.api
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Open the live-room WebSocket and start receiving events.
    ///
    /// Note: `connect_socket` currently spins up a fresh socket. Task 18
    /// will add backoff + onclose-driven reconnect; until then this is a
    /// one-shot connect.
    #[cfg(target_arch = "wasm32")]
    pub async fn connect_socket(
        &mut self,
        on_event: impl FnMut(crate::live_room_socket::ServerEvent) + 'static,
    ) -> Result<(), String> {
        let url = build_ws_url(
            &self.config.api_origin,
            &self.config.session_id,
            &self.config.access_token,
        );
        let sock = crate::live_room_socket::conn::LiveRoomSocket::connect(&url, on_event)?;
        // Replace any prior socket; the old one drops on the next line.
        let old = self.socket.replace(sock);
        if let Some(mut s) = old {
            s.close();
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn connect_socket(
        &mut self,
        _on_event: impl FnMut(crate::live_room_socket::ServerEvent) + 'static,
    ) -> Result<(), String> {
        // No-op on host: live-room sockets are wasm-only.
        Ok(())
    }

    /// Teacher-side: kick off WHIP publish for the main camera. The actual
    /// `getUserMedia` / WHIP call still lives in `live_room_broadcast` for
    /// now (Task 20 will fold it in); this method only stores the result
    /// so `close()` can release it.
    #[cfg(target_arch = "wasm32")]
    pub async fn go_live(&mut self, _transport: TransportMode) -> Result<(), String> {
        // Stubbed — Task 20 will fold the go-live flow from
        // `live_room_broadcast::go_live_flow` into this method. The aggregate
        // already owns the slot; storing the publisher just needs the caller
        // to assign via `set_publisher`.
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn go_live(&mut self, _transport: TransportMode) -> Result<(), String> {
        Ok(())
    }

    /// Set the active WHIP publisher (handing ownership to the session so
    /// `close` can release it). Used by Task 20 to migrate from the local
    /// `use_signal` storage in `live_room_broadcast` to session ownership.
    #[cfg(target_arch = "wasm32")]
    pub fn set_publisher(&mut self, publisher: crate::live_room_whip::WhipPublisher) {
        self.publisher = Some(publisher);
    }

    /// In-call camera switch: replace the publisher's outbound video track
    /// with `track` without renegotiating. Delegates to
    /// `WhipPublisher::replace_video_track`. Errors when no publisher is set
    /// (not yet live) or when the swap fails.
    #[cfg(target_arch = "wasm32")]
    pub async fn replace_main_video_track(
        &self,
        track: &web_sys::MediaStreamTrack,
    ) -> Result<(), String> {
        let publisher = self
            .publisher
            .as_ref()
            .ok_or_else(|| "no active publisher".to_string())?;
        publisher.replace_video_track(track).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn replace_main_video_track(&self, _track: &()) -> Result<(), String> {
        Ok(())
    }

    /// Open a fresh **video-only** camera stream on the chosen `device_id` via
    /// `getUserMedia` — and nothing else. No track replacement, no publisher
    /// touch. This is the clean primitive the broadcast uses to drive an
    /// FX-aware camera switch: the broadcast decides whether to feed the new
    /// stream into the blur bridge (`video_fx::set_source`) or to replace the
    /// publisher's raw video track (`replace_main_video_track`), then handles
    /// stopping the old camera track and updating its own signals.
    ///
    /// Video-only because mic switching is a separate concern; the publisher /
    /// blur bridge keeps whatever audio it already carries. Does NOT require an
    /// active publisher, so it can be called even before/independently of WHIP.
    #[cfg(target_arch = "wasm32")]
    pub async fn open_camera(&self, device_id: &str) -> Result<web_sys::MediaStream, String> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;

        let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
        let media = win
            .navigator()
            .media_devices()
            .map_err(|e| format!("media_devices: {e:?}"))?;

        // Constrain to the requested camera; request video-only so the prior
        // mic / audio pipeline is never disturbed.
        let mut video_constraints = web_sys::MediaTrackConstraints::new();
        if !device_id.is_empty() {
            video_constraints.device_id(&wasm_bindgen::JsValue::from_str(device_id));
        }
        let mut constraints = web_sys::MediaStreamConstraints::new();
        constraints.video(video_constraints.as_ref());
        constraints.audio(&wasm_bindgen::JsValue::FALSE);

        let stream_promise = media
            .get_user_media_with_constraints(&constraints)
            .map_err(|e| format!("getUserMedia: {e:?}"))?;
        let stream_value = JsFuture::from(stream_promise)
            .await
            .map_err(|e| format!("getUserMedia await: {e:?}"))?;
        let stream: web_sys::MediaStream = stream_value
            .dyn_into()
            .map_err(|_| "stream cast".to_string())?;
        Ok(stream)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn open_camera(&self, _device_id: &str) -> Result<(), String> {
        Ok(())
    }

    /// In-call camera switch by device id for the **non-FX path**: open a fresh
    /// camera stream on the chosen `device_id` (via [`open_camera`]) and hand
    /// its video track to the publisher via `replace_video_track`. The audio
    /// track is left untouched (mic switching is a separate concern). Returns
    /// the new `MediaStream` so the caller can wire it onto the local self-view
    /// `<video>` and stop the now-orphaned old camera track.
    ///
    /// NOTE: This BYPASSES the background-blur canvas — when FX is active the
    /// published track is the bridge's canvas captureStream, so replacing the
    /// publisher's video track here would publish the raw camera and break the
    /// blur. The broadcast must call `video_fx::is_active()` first and, when
    /// true, route through `open_camera` + `video_fx::set_source` instead of
    /// this method. See the broadcast camera-switch handler.
    ///
    /// [`open_camera`]: Self::open_camera
    #[cfg(target_arch = "wasm32")]
    pub async fn switch_camera(&self, device_id: &str) -> Result<web_sys::MediaStream, String> {
        use wasm_bindgen::JsCast;

        let publisher = self
            .publisher
            .as_ref()
            .ok_or_else(|| "no active publisher".to_string())?;

        let stream = self.open_camera(device_id).await?;

        let tracks = stream.get_video_tracks();
        let new_track: web_sys::MediaStreamTrack = tracks
            .get(0)
            .dyn_into()
            .map_err(|_| "no video track on new camera stream".to_string())?;

        publisher.replace_video_track(&new_track).await?;
        Ok(stream)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn switch_camera(&self, _device_id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Poll the publisher-side connection quality. `None` when not live.
    #[cfg(target_arch = "wasm32")]
    pub async fn publisher_quality(&self) -> Option<crate::live_room_stats::NetQuality> {
        let publisher = self.publisher.as_ref()?;
        Some(publisher.network_quality().await)
    }

    /// Clone of the publisher's `RtcPeerConnection` (a cheap JS-handle clone),
    /// or `None` when not publishing. Callers poll quality off the returned
    /// handle so they don't hold a `Signal` read guard across the async
    /// `getStats()` await (which could race a concurrent session write).
    #[cfg(target_arch = "wasm32")]
    pub fn publisher_pc(&self) -> Option<web_sys::RtcPeerConnection> {
        self.publisher.as_ref().map(|p| p.pc.clone())
    }

    /// Student-side: subscribe to the teacher's WHEP feed.
    #[cfg(target_arch = "wasm32")]
    pub async fn attach_main(&mut self, url: &str, viewer_jwt: &str) -> Result<(), String> {
        // MediaMTX's WHEP read-auth only accepts the join-minted viewer JWT
        // (signed by the viewer-JWT signer), NOT the backend API session token.
        // Passing self.api.id_token here caused a 403 -> 401 ("WHEP returned 401")
        // and a blank student feed.
        let viewer = crate::live_room_whep::view(url, viewer_jwt).await?;
        // Replace any prior viewer.
        if let Some(mut prev) = self.viewer.take() {
            let _ = prev.close().await;
        }
        self.viewer = Some(viewer);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn attach_main(&mut self, _url: &str, _viewer_jwt: &str) -> Result<(), String> {
        Ok(())
    }

    /// The remote `MediaStream` of the main (teacher) WHEP viewer, if one
    /// has been attached. Returned cloned because `web_sys::MediaStream`
    /// is a JS handle — cloning bumps the JS-side ref count without
    /// copying media. The caller (typically `LiveRoomView::render_webrtc`)
    /// uses this to wire the stream onto the `<video>` element after the
    /// session-owned `attach_main` completes.
    #[cfg(target_arch = "wasm32")]
    pub fn main_remote_stream(&self) -> Option<web_sys::MediaStream> {
        self.viewer.as_ref().map(|v| v.remote_stream.clone())
    }

    #[cfg(target_arch = "wasm32")]
    pub async fn attach_screen(&mut self, url: &str, viewer_jwt: &str) -> Result<(), String> {
        let viewer = crate::live_room_whep::view(url, viewer_jwt).await?;
        if let Some(mut prev) = self.screen_viewer.take() {
            let _ = prev.close().await;
        }
        self.screen_viewer = Some(viewer);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn attach_screen(&mut self, _url: &str, _viewer_jwt: &str) -> Result<(), String> {
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn screen_remote_stream(&self) -> Option<web_sys::MediaStream> {
        self.screen_viewer.as_ref().map(|v| v.remote_stream.clone())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn set_screen_publisher(&mut self, publisher: crate::live_room_whip::WhipPublisher) {
        self.screen_publisher = Some(publisher);
    }

    #[cfg(target_arch = "wasm32")]
    pub async fn stop_screen_share(&mut self) {
        if let Some(mut publisher) = self.screen_publisher.take() {
            let _ = publisher.close().await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn stop_screen_share(&mut self) {}

    /// Open a WHEP subscription onto a promoted student so this participant
    /// hears (and sees) them. `whep_url` is the full URL the server reports in
    /// `StudentPublishing` (built from the public WebRTC base).
    ///
    /// The `StudentPublishing` event fires the instant MediaMTX authorizes the
    /// student's WHIP publish — a hair before the path is actually readable —
    /// so we retry a few times with short backoff instead of giving up on a
    /// transient 404/inactive-path. Without this the WHEP attach can lose the
    /// race and the student stays silent.
    #[cfg(target_arch = "wasm32")]
    pub async fn attach_student(
        &mut self,
        user_id: Uuid,
        whep_url: &str,
        viewer_jwt: &str,
    ) -> Result<(), String> {
        let mut last_err = String::from("WHEP attach never attempted");
        for attempt in 0..4u32 {
            match crate::live_room_whep::view(whep_url, viewer_jwt).await {
                Ok(viewer) => {
                    if let Some(mut prev) = self.students.insert(user_id, viewer) {
                        let _ = prev.close().await;
                    }
                    return Ok(());
                }
                Err(e) => {
                    last_err = e;
                    gloo_timers::future::TimeoutFuture::new(300 * (attempt + 1)).await;
                }
            }
        }
        Err(last_err)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn attach_student(
        &mut self,
        _user_id: Uuid,
        _whep_url: &str,
        _viewer_jwt: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Drop a student WHEP viewer (e.g. when the student is demoted).
    #[cfg(target_arch = "wasm32")]
    pub async fn detach_student(&mut self, user_id: Uuid) {
        if let Some(mut v) = self.students.remove(&user_id) {
            let _ = v.close().await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn detach_student(&mut self, _user_id: Uuid) {}

    /// Teacher-side end-class. Closes local resources **first** (so the
    /// publisher / viewer release before the backend tears the session
    /// down) then POSTs `/end-class`.
    pub async fn end_class(&mut self) -> Result<(), String> {
        self.close().await;
        #[cfg(target_arch = "wasm32")]
        {
            use crate::api::{fetch_json, ApiError};
            let _: serde_json::Value = fetch_json(
                &self.api,
                "POST",
                &format!("/v1/sessions/{}/end-class", self.config.session_id),
                Some(&serde_json::json!({})),
            )
            .await
            .map_err(|e: ApiError| e.to_string())?;
        }
        Ok(())
    }

    /// Release every owned resource. Idempotent: a second call is a no-op.
    ///
    /// Note: `LiveRoomSocket::close` is sync (and idempotent + Drop-backed
    /// per Task 18); `WhipPublisher` / `WhepViewer::close` are async and
    /// consume `self`, so we `take()` and `.await` them.
    pub async fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;

        #[cfg(target_arch = "wasm32")]
        {
            if let Some(mut s) = self.socket.take() {
                s.close();
            }
            if let Some(mut p) = self.publisher.take() {
                let _ = p.close().await;
            }
            if let Some(mut p) = self.screen_publisher.take() {
                let _ = p.close().await;
            }
            if let Some(mut v) = self.viewer.take() {
                let _ = v.close().await;
            }
            if let Some(mut v) = self.screen_viewer.take() {
                let _ = v.close().await;
            }
            let students = std::mem::take(&mut self.students);
            for (_uid, mut v) in students {
                let _ = v.close().await;
            }
        }
    }

    /// 4001-close-code recovery: ask the bridge for a fresh id_token and
    /// reconnect the socket. Stubbed pending Task 18 + the auth refresh
    /// integration on the shell.
    pub async fn reconnect_with_fresh_token(&mut self) {
        // Task 18 wires this against the auth bridge. The aggregate only
        // needs to know how to swap its `access_token` field and reopen
        // the socket; the bridge call lives at the shell.
    }
}

impl Drop for LiveRoomSession {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        // Best-effort close on wasm. On native there is nothing to release.
        #[cfg(target_arch = "wasm32")]
        {
            // Take the resources out so the async block owns them; the
            // session itself is being dropped right now and we can't borrow
            // `&mut self` across the await.
            let socket = self.socket.take();
            let publisher = self.publisher.take();
            let screen_publisher = self.screen_publisher.take();
            let viewer = self.viewer.take();
            let screen_viewer = self.screen_viewer.take();
            let students = std::mem::take(&mut self.students);
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(mut s) = socket {
                    s.close();
                }
                if let Some(mut p) = publisher {
                    let _ = p.close().await;
                }
                if let Some(mut p) = screen_publisher {
                    let _ = p.close().await;
                }
                if let Some(mut v) = viewer {
                    let _ = v.close().await;
                }
                if let Some(mut v) = screen_viewer {
                    let _ = v.close().await;
                }
                for (_uid, mut sv) in students {
                    let _ = sv.close().await;
                }
            });
        }
        self.closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_api() -> ApiContext {
        ApiContext {
            base_url: String::new(),
            id_token: String::new(),
        }
    }

    fn dummy_config() -> SessionConfig {
        SessionConfig {
            session_id: "session-1".into(),
            api_origin: "http://localhost:3000".into(),
            access_token: "tok".into(),
            viewer_jwt: Some("viewer.jwt".into()),
        }
    }

    /// `close()` must be a no-op the second time around (no panics, the
    /// `closed` flag stays set).
    #[test]
    fn close_is_idempotent() {
        // The host build of `close()` is sync-friendly because every
        // wasm-only branch compiles out. We poll the future manually to
        // avoid needing a runtime.
        use std::pin::Pin;
        use std::task::{Context, Poll};

        fn run<F: std::future::Future>(mut fut: F) {
            // Safety: future is on the stack and we hold it pinned via
            // `Pin::new_unchecked` for exactly this call. We assume the
            // host-build close() is ready immediately, which it is because
            // every `.await` lives behind `cfg(target_arch = "wasm32")`.
            let waker = futures_task_noop_waker();
            let mut cx = Context::from_waker(&waker);
            // SAFETY: we never move `fut` after pinning.
            let mut pinned = unsafe { Pin::new_unchecked(&mut fut) };
            match pinned.as_mut().poll(&mut cx) {
                Poll::Ready(_) => {}
                Poll::Pending => panic!("host close() should complete synchronously"),
            }
        }

        let mut session = LiveRoomSession::new(dummy_config(), dummy_api());
        assert!(!session.is_closed());
        run(session.close());
        assert!(session.is_closed());
        // Second call: still no panic, still closed.
        run(session.close());
        assert!(session.is_closed());
    }

    /// `build_ws_url` must percent-encode the access token so JWT
    /// characters (`+`, `/`, `=`) survive the URL boundary.
    #[test]
    fn build_ws_url_urlencodes_token() {
        let url = build_ws_url("http://localhost:3000", "session-1", "abc+def/ghi=jkl");
        assert!(
            url.starts_with("ws://localhost:3000/v1/sessions/session-1/socket?access_token="),
            "unexpected prefix: {url}",
        );
        assert!(url.contains("abc%2Bdef%2Fghi%3Djkl"), "not encoded: {url}");
        // Confirm raw special chars do not survive.
        assert!(!url.contains("abc+def"), "raw + leaked: {url}");
        assert!(!url.contains("ghi=jkl"), "raw = leaked: {url}");
    }

    #[test]
    fn build_ws_url_picks_wss_for_https_origin() {
        let url = build_ws_url("https://api.example.com", "s", "t");
        assert!(url.starts_with("wss://api.example.com/"), "got: {url}");
    }

    #[test]
    fn whep_url_for_path_trims_duplicate_slashes() {
        assert_eq!(
            whep_url_for_path("http://localhost:8889/", "/aula/t/c/s/student/u"),
            "http://localhost:8889/aula/t/c/s/student/u/whep"
        );
    }

    #[test]
    fn session_config_carries_viewer_jwt() {
        assert_eq!(dummy_config().viewer_jwt.as_deref(), Some("viewer.jwt"));
    }

    // --- minimal noop waker so we can drive close() futures on host ---
    fn futures_task_noop_waker() -> std::task::Waker {
        use std::task::{RawWaker, RawWakerVTable, Waker};
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        fn wake(_: *const ()) {}
        fn wake_by_ref(_: *const ()) {}
        fn drop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }
}
