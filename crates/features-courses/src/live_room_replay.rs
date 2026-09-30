// crates/features-courses/src/live_room_replay.rs
//! Recording playback view with time-synced chat side panel.

use crate::api::{self, fetch_json, ApiError};
use crate::attendance_panel::AttendancePanel;
use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::recording_chapters::RecordingChapters;
use design_system::{
    Button, ButtonVariant, EmptyState, EmptyStateVariant, HeadingLevel, Loading, PageHeader,
    PageHeaderVariant,
};
use dioxus::prelude::*;
use serde::Deserialize;

#[derive(Deserialize, Clone, PartialEq, Default)]
pub struct RecordingDto {
    pub session_id: String,
    pub processing_status: String,
    pub processing_error: Option<String>,
    pub duration_seconds: Option<i64>,
    pub started_at: Option<String>,
    pub playback_url: Option<String>,
    /// The same file signed to be saved rather than played. Absent from
    /// backends that predate it.
    #[serde(default)]
    pub download_url: Option<String>,
    pub course_title: String,
    pub instructor_user_id: Option<String>,
}

/// How long a paused replay keeps its playback URL before re-signing it: well
/// inside the backend's 15-minute presign lifetime.
#[cfg(target_arch = "wasm32")]
const REPLAY_RESIGN_MS: f64 = 12.0 * 60_000.0;

/// Re-sign the recording and point the replay `<video>` at the fresh URL,
/// resuming from the same position.
///
/// The playback URL is presigned for 15 minutes and a replay easily outlives
/// that: the browser streams the file in ranges as it plays, the first range
/// requested after expiry is refused, and the video stops with an error.
#[cfg(target_arch = "wasm32")]
async fn resume_with_fresh_url(cx: &api::ApiContext, session_id: &str) {
    use wasm_bindgen::JsCast;
    let Ok(fresh) = fetch_json::<RecordingDto>(
        cx,
        "GET",
        &format!("/v1/sessions/{session_id}/recording"),
        None::<&()>,
    )
    .await
    else {
        return;
    };
    let Some(url) = fresh.playback_url else {
        return;
    };
    let Some(media) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("live-room-replay-video"))
        .and_then(|el| el.dyn_into::<web_sys::HtmlMediaElement>().ok())
    else {
        return;
    };
    let at = media.current_time();
    let was_playing = !media.paused();
    media.set_src(&url);
    // Before metadata loads this sets where playback starts, so no seek is lost.
    media.set_current_time(at);
    if was_playing {
        let _ = media.play();
    }
}

#[derive(Deserialize, Clone, PartialEq)]
struct RecordingChatMessageDto {
    pub id: String,
    pub sender_user_id: String,
    pub sender_display_name: String,
    pub body: String,
    pub video_offset_seconds: f64,
    pub deleted: bool,
}

#[derive(Deserialize, Clone, PartialEq, Default)]
struct RecordingChatWindow {
    pub messages: Vec<RecordingChatMessageDto>,
}

/// Width, in playback seconds, of one replay-chat refetch window. The
/// `currentTime` poll only publishes a new value when the playhead crosses a
/// bucket boundary, which is what bounds the transcript refetch rate.
pub const CHAT_BUCKET_SECONDS: f64 = 30.0;

/// How far the playhead may move between two 500ms polls before the jump is
/// read as a SEEK rather than ordinary playback. Ordinary playback advances
/// ~0.5s per tick (at most ~1s at 2x), so 2s never misfires. A seek bypasses
/// the bucket throttle: without it, scrubbing forward inside the current
/// bucket would leave the chat pane up to [`CHAT_BUCKET_SECONDS`] behind the
/// new position, which the pre-throttle 2 Hz poll never did.
pub const SEEK_JUMP_SECONDS: f64 = 2.0;

/// The refetch bucket a playhead position falls into. Pure so the throttle is
/// unit-testable on host. Negative / non-finite positions clamp to bucket 0.
pub fn chat_bucket(seconds: f64) -> i64 {
    if seconds.is_nan() || seconds <= 0.0 {
        return 0;
    }
    (seconds / CHAT_BUCKET_SECONDS) as i64
}

/// Whether the playhead moved further between two polls than playback alone
/// could explain — i.e. the viewer scrubbed. Pure so it is testable on host.
/// A non-finite `previous` (the initial sentinel) always counts as a seek.
pub fn is_seek(previous: f64, current: f64) -> bool {
    if !previous.is_finite() || !current.is_finite() {
        return true;
    }
    (current - previous).abs() > SEEK_JUMP_SECONDS
}

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomReplayProps {
    pub session_id: String,
    pub course_title: String,
    pub instructor_name: Option<String>,
    pub is_teacher: bool,
}

pub fn LiveRoomReplay(props: LiveRoomReplayProps) -> Element {
    let cx = api::use_api();
    let session_id = props.session_id.clone();

    let recording = use_resource(move || {
        let cx = cx.clone();
        let session_id = session_id.clone();
        async move {
            fetch_json::<RecordingDto>(
                &cx,
                "GET",
                &format!("/v1/sessions/{session_id}/recording"),
                None::<&()>,
            )
            .await
        }
    });

    match &*recording.read_unchecked() {
        Some(Ok(rec)) => render_with_recording(&props, rec),
        Some(Err(ApiError::Status(404, _))) => rsx! {
            div { class: "live-room-replay-empty live-room-replay motion-page",
                EmptyState {
                    title: "Class has ended".to_string(),
                    description: "No recording is available for this session.".to_string(),
                    variant: EmptyStateVariant::Subtle,
                    cta: rsx! {
                        a { class: "ds-button ds-button--secondary", href: "/", "Back to dashboard" }
                    },
                }
            }
        },
        Some(Err(_)) => rsx! {
            div { class: "live-room-replay motion-page",
                EmptyState {
                    title: "Couldn't load recording".to_string(),
                    description: "Please refresh the page and try again.".to_string(),
                    variant: EmptyStateVariant::Subtle,
                    cta: None,
                }
            }
        },
        None => rsx! {
            div { class: "live-room-replay motion-page",
                Loading { message: "Loading recording\u{2026}".to_string() }
            }
        },
    }
}

/// The course name for the replay header. A route that opened the replay
/// without joining (a class that ended outside the join window) has no title
/// to pass, so fall back to the one the recording carries.
fn header_title(props: &LiveRoomReplayProps, rec: &RecordingDto) -> String {
    if props.course_title.is_empty() {
        rec.course_title.clone()
    } else {
        props.course_title.clone()
    }
}

fn render_with_recording(props: &LiveRoomReplayProps, rec: &RecordingDto) -> Element {
    match rec.processing_status.as_str() {
        "available" => render_available(props, rec),
        "pending" | "remuxing" | "uploading" => rsx! {
            div { class: "live-room-replay-processing live-room-replay motion-page",
                PageHeader {
                    kicker: "Replay".to_string(),
                    title: header_title(props, rec),
                    subtitle: "Recording is being processed (usually 5-15 min after class ends).".to_string(),
                    variant: PageHeaderVariant::Hero,
                    as_tag: HeadingLevel::H2,
                }
                p { class: "muted", "Refresh this page to check again." }
            }
        },
        "failed" => render_failed(props, rec),
        other => rsx! {
            div { class: "live-room-replay motion-page",
                EmptyState {
                    title: "Unknown recording status".to_string(),
                    description: format!("Status: {other}"),
                    variant: EmptyStateVariant::Subtle,
                    cta: None,
                }
            }
        },
    }
}

fn render_available(props: &LiveRoomReplayProps, rec: &RecordingDto) -> Element {
    let session_id = props.session_id.clone();
    let cx = api::use_api();
    let video_seconds = use_signal(|| 0.0_f64);
    let chat_window = use_signal(Vec::<ChatMessage>::new);

    // 500ms polling effect: reads video.currentTime and drives video_seconds.
    // The signal is only written when the playhead crosses a
    // `CHAT_BUCKET_SECONDS` boundary, so the chat effect below (which
    // subscribes to it) wakes at most once per bucket instead of twice a
    // second — `Signal::set` notifies unconditionally, so writing the raw
    // seconds refetched the whole transcript ~2x/second for the entire
    // playback, even while paused.
    #[cfg(target_arch = "wasm32")]
    let mut video_seconds_for_poll = video_seconds;
    #[cfg(not(target_arch = "wasm32"))]
    let video_seconds_for_poll = video_seconds;
    // `spawn_local` tasks are not scope-scoped: without a stop flag the 500ms
    // timer outlives unmount and a later write would land in a dropped
    // generational-box slot. Mirrors the network-quality poll in
    // `live_room_broadcast`.
    let stop: std::rc::Rc<std::cell::Cell<bool>> =
        use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    {
        let stop_on_drop = stop.clone();
        use_drop(move || stop_on_drop.set(true));
    }
    let started: std::rc::Rc<std::cell::Cell<bool>> =
        use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    let cx_for_poll = cx.clone();
    let session_id_for_poll = session_id.clone();
    use_effect(move || {
        if started.get() {
            return;
        }
        started.set(true);
        #[cfg(target_arch = "wasm32")]
        {
            let stop = stop.clone();
            let cx = cx_for_poll.clone();
            let session_id = session_id_for_poll.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let mut last_bucket: i64 = -1;
                let mut last_position = f64::NEG_INFINITY;
                let mut last_refresh = f64::NEG_INFINITY;
                let mut signed_at = js_sys::Date::now();
                loop {
                    if stop.get() {
                        break;
                    }
                    if let Some(win) = web_sys::window() {
                        if let Some(doc) = win.document() {
                            if let Some(el) = doc.get_element_by_id("live-room-replay-video") {
                                use wasm_bindgen::JsCast;
                                if let Ok(media) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                                    // An expired signature surfaces as a network
                                    // error mid-play, or as an unloadable source
                                    // when playback (re)starts. Re-sign, at most
                                    // once per 10s so a truly broken file cannot
                                    // loop.
                                    let now = js_sys::Date::now();
                                    if media.error().is_some() && now - last_refresh > 10_000.0 {
                                        last_refresh = now;
                                        signed_at = now;
                                        resume_with_fresh_url(&cx, &session_id).await;
                                    } else if media.paused() && now - signed_at > REPLAY_RESIGN_MS {
                                        // A paused replay can sit open longer
                                        // than the signature lasts; re-sign it
                                        // quietly so pressing play later never
                                        // meets an expired link.
                                        signed_at = now;
                                        resume_with_fresh_url(&cx, &session_id).await;
                                    }
                                    let t = media.current_time();
                                    let bucket = chat_bucket(t);
                                    // Steady-state: one write per bucket. A
                                    // seek also writes, so scrubbing inside
                                    // the current bucket still refreshes the
                                    // pane immediately.
                                    let seeked = is_seek(last_position, t);
                                    last_position = t;
                                    if bucket != last_bucket || seeked {
                                        last_bucket = bucket;
                                        if stop.get() {
                                            break;
                                        }
                                        video_seconds_for_poll.set(t);
                                    }
                                }
                            }
                        }
                    }
                    gloo_timers::future::TimeoutFuture::new(500).await;
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (video_seconds_for_poll, &cx_for_poll, &session_id_for_poll);
        }
    });

    let session_id_for_effect = session_id.clone();
    let cx_for_effect = cx.clone();
    use_effect(move || {
        #[cfg(target_arch = "wasm32")]
        {
            // Throttling lives in the poll above: this effect only wakes when
            // the playhead crosses a `CHAT_BUCKET_SECONDS` boundary. The
            // window still starts at 0 so the pane shows the full transcript
            // up to the playhead (plus a small lookahead), as it always has.
            let secs = *video_seconds.read();
            let to_secs = secs + 5.0;
            let cx = cx_for_effect.clone();
            let session_id = session_id_for_effect.clone();
            let mut chat_window_set = chat_window;
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(window) = fetch_json::<RecordingChatWindow>(
                    &cx, "GET",
                    &format!("/v1/sessions/{session_id}/recording/chat?from_seconds=0&to_seconds={to_secs}"),
                    None::<&()>,
                ).await {
                    let mapped: Vec<ChatMessage> = window.messages.into_iter().map(|m| ChatMessage {
                        id: m.id,
                        sender_display_name: m.sender_display_name,
                        body: m.body,
                        created_at: format!("@{:.1}s", m.video_offset_seconds),
                        deleted: m.deleted,
                    }).collect();
                    chat_window_set.set(mapped);
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (
                cx_for_effect.clone(),
                session_id_for_effect.clone(),
                video_seconds,
                chat_window,
            );
        }
    });

    let url = rec.playback_url.clone().unwrap_or_default();
    // "Download recording" uses `download_url`: the file, presigned so the
    // store answers `Content-Disposition: attachment` and the browser saves
    // it. The plain playback URL cannot be downloaded from here — it lives on
    // the storage origin, where browsers ignore `<a download>`, so the button
    // used to navigate away and just play the video. The signature lasts 15
    // minutes and this page stays open far longer, so a click fetches a fresh
    // one first; the href is the fallback. Hidden when there's no URL
    // (shouldn't happen for "available").
    let has_url = !url.is_empty();
    let download_href = rec.download_url.clone().unwrap_or_else(|| url.clone());
    let is_teacher = props.is_teacher;
    let on_download = {
        let cx = cx.clone();
        let session_id = session_id.clone();
        let fallback = download_href.clone();
        move |evt: MouseEvent| {
            #[cfg(target_arch = "wasm32")]
            {
                evt.prevent_default();
                let cx = cx.clone();
                let session_id = session_id.clone();
                let fallback = fallback.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let fresh = fetch_json::<RecordingDto>(
                        &cx,
                        "GET",
                        &format!("/v1/sessions/{session_id}/recording"),
                        None::<&()>,
                    )
                    .await
                    .ok()
                    .and_then(|r| r.download_url);
                    if let Some(win) = web_sys::window() {
                        let _ = win.location().assign(&fresh.unwrap_or(fallback));
                    }
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = (evt, &cx, &session_id, &fallback);
        }
    };

    rsx! {
        div { class: "live-room-replay motion-page",
            PageHeader {
                kicker: "Replay".to_string(),
                title: header_title(props, rec),
                subtitle: props
                    .instructor_name
                    .clone()
                    .map(|n| format!("Recorded session · {n}"))
                    .unwrap_or_else(|| "Recorded session".to_string()),
                variant: PageHeaderVariant::Hero,
                as_tag: HeadingLevel::H2,
            }
            div { class: "live-room-replay-grid",
                div { class: "replay-video-pane live-room-stage",
                    video {
                        id: "live-room-replay-video",
                        src: "{url}",
                        controls: true,
                        playsinline: true,
                        class: "replay-video",
                    }
                    if has_url {
                        div { class: "replay-video-actions",
                            a {
                                class: "ds-button ds-button--secondary ds-button--sm replay-download",
                                href: "{download_href}",
                                rel: "noopener",
                                onclick: on_download,
                                "Download recording"
                            }
                        }
                    }
                }
                div { class: "replay-chat-pane",
                    RecordingChapters {
                        session_id: session_id.clone(),
                        is_teacher,
                    }
                    LiveRoomChat {
                        messages: chat_window.read().clone(),
                        is_teacher: false,
                        on_send: move |_b: String| {},
                        on_delete: move |_id: String| {},
                    }
                }
            }
            // Staff-only attendance report. Self-hides for students because
            // the backend 403s non-staff viewers (handled inside the panel).
            AttendancePanel { session_id: session_id.clone() }
            crate::session_feedback::SessionFeedback {
                session_id: session_id.clone(),
                is_teacher,
            }
        }
    }
}

fn render_failed(props: &LiveRoomReplayProps, rec: &RecordingDto) -> Element {
    let session_id = props.session_id.clone();
    let is_teacher = props.is_teacher;
    let cx = api::use_api();
    let on_retry = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let cx = cx.clone();
            let session_id = session_id.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let _: Result<RecordingDto, _> = fetch_json(
                    &cx,
                    "POST",
                    &format!("/v1/sessions/{session_id}/recording/retry"),
                    Some(&serde_json::json!({})),
                )
                .await;
                if let Some(win) = web_sys::window() {
                    let _ = win.location().reload();
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (cx.clone(), session_id.clone());
        }
    };
    let err_text = rec.processing_error.clone().unwrap_or_default();
    rsx! {
        div { class: "live-room-replay-failed live-room-replay motion-page",
            if is_teacher {
                EmptyState {
                    title: "Recording failed to process".to_string(),
                    description: if err_text.is_empty() {
                        "Try processing again to recover the recording.".to_string()
                    } else {
                        err_text.clone()
                    },
                    variant: EmptyStateVariant::Subtle,
                    cta: rsx! {
                        Button {
                            label: "Retry processing".to_string(),
                            variant: ButtonVariant::Primary,
                            on_click: on_retry,
                        }
                    },
                }
            } else {
                EmptyState {
                    title: "Recording failed to process".to_string(),
                    description: "Please ask your instructor to retry the recording.".to_string(),
                    variant: EmptyStateVariant::Subtle,
                    cta: None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_header_falls_back_to_the_recordings_course_title() {
        let rec = RecordingDto {
            course_title: "Physics".into(),
            ..Default::default()
        };
        let props = |title: &str| LiveRoomReplayProps {
            session_id: "s".into(),
            course_title: title.into(),
            instructor_name: None,
            is_teacher: false,
        };
        assert_eq!(header_title(&props(""), &rec), "Physics");
        assert_eq!(header_title(&props("Chemistry"), &rec), "Chemistry");
    }

    #[test]
    fn chat_bucket_advances_every_thirty_seconds() {
        assert_eq!(chat_bucket(0.0), 0);
        assert_eq!(chat_bucket(29.9), 0);
        assert_eq!(chat_bucket(30.0), 1);
        assert_eq!(chat_bucket(59.9), 1);
        assert_eq!(chat_bucket(90.0), 3);
    }

    #[test]
    fn chat_bucket_clamps_non_positive_and_nan_positions() {
        assert_eq!(chat_bucket(-5.0), 0);
        assert_eq!(chat_bucket(f64::NAN), 0);
    }

    #[test]
    fn is_seek_ignores_ordinary_playback_but_catches_a_scrub() {
        assert!(!is_seek(10.0, 10.5));
        assert!(!is_seek(10.0, 12.0));
        assert!(is_seek(10.0, 25.0));
        assert!(is_seek(25.0, 10.0));
        // The initial sentinel forces the very first write.
        assert!(is_seek(f64::NEG_INFINITY, 0.0));
        assert!(is_seek(f64::NAN, 0.0));
    }

    #[test]
    fn chat_bucket_is_stable_across_a_half_second_poll_window() {
        // The poll ticks twice a second; within one bucket every tick must map
        // to the same value so the chat effect is not re-woken.
        let mut t = 0.0_f64;
        let mut changes = 0;
        let mut last = -1_i64;
        while t < 30.0 {
            let bucket = chat_bucket(t);
            if bucket != last {
                last = bucket;
                changes += 1;
            }
            t += 0.5;
        }
        assert_eq!(changes, 1, "one write per bucket, not one per tick");
    }
}
