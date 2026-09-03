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
//! Browser builds own typed WebRTC handles directly. Native builds keep those
//! media objects inside the WebView bridge, while this aggregate still owns
//! the room socket and invokes the same explicit route teardown contract.

use crate::api::ApiContext;
use dioxus::prelude::{ReadableExt, Signal, WritableExt};
#[cfg(target_arch = "wasm32")]
use std::collections::HashMap;
#[cfg(target_arch = "wasm32")]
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

/// Build the WebSocket URL the client uses to connect to the live room.
/// Pure function — no I/O — so it is unit-testable on host.
///
/// Percent-encodes the access token so that JWTs containing `+`, `/`,
/// or `=` survive the URL boundary intact. The server (after the
/// auth-middleware change in the design doc) decodes the value with
/// `percent_encoding::percent_decode_str`.
pub fn build_ws_url(
    api_origin: &str,
    session_id: &str,
    access_token: &str,
    workspace_id: Option<&str>,
) -> String {
    let scheme = if api_origin.starts_with("https") {
        "wss"
    } else {
        "ws"
    };
    let host = api_origin
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let mut url = format!(
        "{scheme}://{host}/v1/sessions/{session_id}/socket?access_token={}",
        urlencoding::encode(access_token)
    );
    if let Some(workspace_id) = workspace_id.filter(|value| !value.trim().is_empty()) {
        url.push_str("&workspace_id=");
        url.push_str(&urlencoding::encode(workspace_id.trim()));
    }
    url
}

pub fn whep_url_for_path(api_origin: &str, path: &str) -> String {
    format!(
        "{}/{}/whep",
        api_origin.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

// ---------------------------------------------------------------------------
// Guard-free async helpers
// ---------------------------------------------------------------------------
// Dioxus signal guards must never be held across an `.await`: any other task
// that reads or writes the same signal while a guard is outstanding panics,
// and on wasm a panic aborts the whole UI (white screen). The helpers in this
// section let flows await network work (WHEP negotiation, getUserMedia,
// replaceTrack, session teardown) with NO session-signal guard outstanding;
// the signal is only touched inside short synchronous sections.

/// Run an async WHEP subscribe for a promoted student, retrying the
/// transient-inactive window right after MediaMTX authorizes the publish.
/// Returns the viewer; the caller installs it with a synchronous
/// [`LiveRoomSession::set_student_viewer`] so no signal guard is ever held
/// across the network awaits.
#[cfg(target_arch = "wasm32")]
pub async fn subscribe_student(
    whep_url: &str,
    viewer_jwt: &str,
) -> Result<crate::live_room_whep::WhepViewer, String> {
    let mut last_err = String::from("WHEP attach never attempted");
    for attempt in 0..4u32 {
        match crate::live_room_whep::view(whep_url, viewer_jwt).await {
            Ok(viewer) => return Ok(viewer),
            Err(e) => {
                last_err = e;
                gloo_timers::future::TimeoutFuture::new(300 * (attempt + 1)).await;
            }
        }
    }
    Err(last_err)
}

/// Open a fresh **video-only** camera stream (see
/// [`LiveRoomSession::open_camera`]) as a free function so callers never hold
/// a session-signal guard across `getUserMedia`.
#[cfg(target_arch = "wasm32")]
pub async fn open_camera_stream(device_id: &str) -> Result<web_sys::MediaStream, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
    let media = win
        .navigator()
        .media_devices()
        .map_err(|e| format!("media_devices: {e:?}"))?;

    // Constrain to the requested camera; request video-only so the prior
    // mic / audio pipeline is never disturbed.
    let video_constraints = web_sys::MediaTrackConstraints::new();
    if !device_id.is_empty() {
        video_constraints.set_device_id(&wasm_bindgen::JsValue::from_str(device_id));
    }
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_video(video_constraints.as_ref());
    constraints.set_audio(&wasm_bindgen::JsValue::FALSE);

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

/// Swap an outbound video track onto the publisher's video `RtcRtpSender`
/// (see `WhipPublisher::replace_video_track`) as a free function so callers
/// never hold a session-signal guard across the `replaceTrack` await. Grab
/// the sender synchronously first with
/// [`LiveRoomSession::publisher_video_sender`].
#[cfg(target_arch = "wasm32")]
pub async fn replace_video_track_on_sender(
    sender: &web_sys::RtcRtpSender,
    track: &web_sys::MediaStreamTrack,
) -> Result<(), String> {
    wasm_bindgen_futures::JsFuture::from(sender.replace_track(Some(track)))
        .await
        .map_err(|e| format!("replace_track: {e:?}"))?;
    Ok(())
}

/// Take the session out of its signal, run `close()` to completion, and put
/// the (now quiescent) session back. Holding no signal guard across the
/// teardown awaits means concurrent socket-event tasks and the network-quality
/// poll can freely touch the signal instead of panicking. Used by the
/// route-exit drop (where the close does network DELETEs that take seconds)
/// and by End Class before the server POST.
pub async fn take_and_close(mut signal: Signal<LiveRoomSession>) {
    let (config, api) = {
        let session = signal.read();
        (session.config.clone(), session.api.clone())
    };
    let mut owned = std::mem::replace(&mut *signal.write(), LiveRoomSession::new(config, api));
    owned.close().await;
    *signal.write() = owned;
}

// ---------------------------------------------------------------------------
// LiveRoomSession
// ---------------------------------------------------------------------------

/// Aggregate owning the per-route live-room resources.
///
/// Media object ownership is renderer-specific, but the lifecycle and socket
/// ownership surface is uniform.
pub struct LiveRoomSession {
    config: SessionConfig,
    api: ApiContext,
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

    fn begin_close(&mut self) -> bool {
        if self.closed {
            false
        } else {
            self.closed = true;
            true
        }
    }

    /// Open the live-room WebSocket and start receiving events.
    ///
    /// The UI-level persistent driver adds token refresh and reconnect policy;
    /// this lower-level method replaces any previously owned connection.
    pub async fn connect_socket(
        &mut self,
        on_event: impl FnMut(crate::live_room_socket::ServerEvent) + 'static,
    ) -> Result<(), String> {
        let workspace_id = crate::api::selected_workspace_id();
        let url = build_ws_url(
            &self.config.api_origin,
            &self.config.session_id,
            &self.config.access_token,
            workspace_id.as_deref(),
        );
        let sock = crate::live_room_socket::conn::LiveRoomSocket::connect(&url, on_event)?;
        // Replace any prior socket; the old one drops on the next line.
        let old = self.socket.replace(sock);
        if let Some(mut s) = old {
            s.close();
        }
        Ok(())
    }

    /// Set the active WHIP publisher (handing ownership to the session so
    /// `close` can release it). Browser publish orchestration hands the live
    /// publisher over immediately after negotiation.
    #[cfg(target_arch = "wasm32")]
    pub fn set_publisher(&mut self, publisher: crate::live_room_whip::WhipPublisher) {
        self.publisher = Some(publisher);
    }

    /// Stop only the main camera/microphone publisher while keeping the room
    /// socket and any viewer state alive. This is intentionally narrower than
    /// [`Self::close`]: diagnostics can recover a failed WHIP publish without
    /// tearing down chat, presence, or forcing a full page reload.
    #[cfg(target_arch = "wasm32")]
    pub async fn stop_publishing(&mut self) {
        if let Some(mut publisher) = self.publisher.take() {
            let _ = publisher.close().await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn stop_publishing(&mut self) {
        let _ = crate::live_room_native::stop_publisher("main", Some("broadcast-self-video")).await;
    }

    /// Synchronously take the main publisher out of the session. The caller
    /// awaits `WhipPublisher::close` on the **owned** value so no signal
    /// guard is ever held across the teardown awaits (see the guard-free
    /// helpers note at the top of this file).
    #[cfg(target_arch = "wasm32")]
    pub fn take_publisher(&mut self) -> Option<crate::live_room_whip::WhipPublisher> {
        self.publisher.take()
    }

    /// Synchronously take the screen publisher out of the session (same
    /// contract as [`Self::take_publisher`]).
    #[cfg(target_arch = "wasm32")]
    pub fn take_screen_publisher(&mut self) -> Option<crate::live_room_whip::WhipPublisher> {
        self.screen_publisher.take()
    }

    /// Synchronously install a negotiated main (teacher feed) WHEP viewer,
    /// returning the previous viewer if one existed. The caller closes the
    /// returned viewer on an owned value (`prev.close().await` in a detached
    /// task) so no signal guard is held across its network DELETE.
    #[cfg(target_arch = "wasm32")]
    pub fn set_main_viewer(
        &mut self,
        viewer: crate::live_room_whep::WhepViewer,
    ) -> Option<crate::live_room_whep::WhepViewer> {
        self.viewer.replace(viewer)
    }

    /// Synchronously install a negotiated screen-share WHEP viewer (same
    /// contract as [`Self::set_main_viewer`]).
    #[cfg(target_arch = "wasm32")]
    pub fn set_screen_viewer(
        &mut self,
        viewer: crate::live_room_whep::WhepViewer,
    ) -> Option<crate::live_room_whep::WhepViewer> {
        self.screen_viewer.replace(viewer)
    }

    /// Synchronously install a negotiated promoted-student WHEP viewer,
    /// returning the previous viewer for that student if one existed.
    #[cfg(target_arch = "wasm32")]
    pub fn set_student_viewer(
        &mut self,
        user_id: Uuid,
        viewer: crate::live_room_whep::WhepViewer,
    ) -> Option<crate::live_room_whep::WhepViewer> {
        self.students.insert(user_id, viewer)
    }

    /// Synchronously take a promoted student's WHEP viewer out of the
    /// session (e.g. on `Demoted`). The caller closes the returned viewer on
    /// an owned value.
    #[cfg(target_arch = "wasm32")]
    pub fn take_student_viewer(
        &mut self,
        user_id: Uuid,
    ) -> Option<crate::live_room_whep::WhepViewer> {
        self.students.remove(&user_id)
    }

    /// Clone of the publisher's outbound **video** `RtcRtpSender`, if one is
    /// live. Synchronous by design: the camera-switch flows grab the sender
    /// inside a short guard section, then run the `replaceTrack` await on the
    /// cloned handle via [`replace_video_track_on_sender`] — never holding a
    /// signal guard across it.
    #[cfg(target_arch = "wasm32")]
    pub fn publisher_video_sender(&self) -> Option<web_sys::RtcRtpSender> {
        use wasm_bindgen::JsCast;
        let publisher = self.publisher.as_ref()?;
        let senders = publisher.pc.get_senders();
        (0..senders.length()).find_map(|i| {
            let sender = senders.get(i).dyn_into::<web_sys::RtcRtpSender>().ok()?;
            let track = sender.track()?;
            (track.kind() == "video").then_some(sender)
        })
    }

    /// Clone of the publisher's `RtcPeerConnection` (a cheap JS-handle clone),
    /// or `None` when not publishing. Callers poll quality off the returned
    /// handle so they don't hold a `Signal` read guard across the async
    /// `getStats()` await (which could race a concurrent session write).
    #[cfg(target_arch = "wasm32")]
    pub fn publisher_pc(&self) -> Option<web_sys::RtcPeerConnection> {
        self.publisher.as_ref().map(|p| p.pc.clone())
    }

    /// The remote `MediaStream` of the main (teacher) WHEP viewer, if one
    /// has been attached. Returned cloned because `web_sys::MediaStream`
    /// is a JS handle — cloning bumps the JS-side ref count without
    /// copying media. The caller (typically `LiveRoomView::render_webrtc`)
    /// uses this to wire the stream onto the `<video>` element after the
    /// session-owned WHEP attach completes.
    #[cfg(target_arch = "wasm32")]
    pub fn main_remote_stream(&self) -> Option<web_sys::MediaStream> {
        self.viewer.as_ref().map(|v| v.remote_stream.clone())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn screen_remote_stream(&self) -> Option<web_sys::MediaStream> {
        self.screen_viewer.as_ref().map(|v| v.remote_stream.clone())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn set_screen_publisher(&mut self, publisher: crate::live_room_whip::WhipPublisher) {
        self.screen_publisher = Some(publisher);
    }

    /// Release every owned resource. Idempotent: a second call is a no-op.
    ///
    /// `LiveRoomSocket::close` is synchronous and idempotent; browser
    /// `WhipPublisher` / `WhepViewer::close` are async, so we `take()` and await
    /// them. Native media objects are closed by one bounded bridge operation.
    pub async fn close(&mut self) {
        if !self.begin_close() {
            return;
        }

        if let Some(mut socket) = self.socket.take() {
            socket.close();
        }

        #[cfg(target_arch = "wasm32")]
        {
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
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = crate::live_room_native::close_all().await;
        }
    }
}

impl Drop for LiveRoomSession {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        // Synchronously stop the room socket on every renderer. Browser media
        // handles finish in a local task; native routes call `close()` so the
        // WebView bridge can await its teardown requests.
        if let Some(mut socket) = self.socket.take() {
            socket.close();
        }
        #[cfg(target_arch = "wasm32")]
        {
            // Take the resources out so the async block owns them; the
            // session itself is being dropped right now and we can't borrow
            // `&mut self` across the await.
            let publisher = self.publisher.take();
            let screen_publisher = self.screen_publisher.take();
            let viewer = self.viewer.take();
            let screen_viewer = self.screen_viewer.take();
            let students = std::mem::take(&mut self.students);
            wasm_bindgen_futures::spawn_local(async move {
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

    /// The pure lifecycle gate makes a second close a no-op before renderer
    /// resources are touched. Actual native teardown requires a Dioxus runtime
    /// and is covered by the bridge contract tests.
    #[test]
    fn close_is_idempotent() {
        let mut session = LiveRoomSession::new(dummy_config(), dummy_api());
        assert!(!session.is_closed());
        assert!(session.begin_close());
        assert!(session.is_closed());
        assert!(!session.begin_close());
        assert!(session.is_closed());
    }

    /// `build_ws_url` must percent-encode the access token so JWT
    /// characters (`+`, `/`, `=`) survive the URL boundary.
    #[test]
    fn build_ws_url_urlencodes_token() {
        let url = build_ws_url(
            "http://localhost:3000",
            "session-1",
            "abc+def/ghi=jkl",
            None,
        );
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
        let url = build_ws_url("https://api.example.com", "s", "t", None);
        assert!(url.starts_with("wss://api.example.com/"), "got: {url}");
    }

    #[test]
    fn build_ws_url_carries_workspace_selection() {
        let workspace = "11111111-1111-1111-1111-111111111111";
        let url = build_ws_url("https://api.example.com", "s", "t", Some(workspace));
        assert!(
            url.ends_with(&format!("&workspace_id={workspace}")),
            "got: {url}"
        );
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
}
