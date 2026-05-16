// crates/features-courses/src/live_room_replay.rs
//! Recording playback view with time-synced chat side panel.

use crate::api::{self, fetch_json, ApiError};
use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use design_system::Button;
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
    pub course_title: String,
    pub instructor_user_id: Option<String>,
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
            div { class: "live-room-replay-empty",
                h2 { "Class has ended" }
                p { "No recording is available for this session." }
            }
        },
        Some(Err(_)) => rsx! {
            div { class: "form-error", "Couldn't load recording. Please refresh." }
        },
        None => rsx! { div { "Loading recording\u{2026}" } },
    }
}

fn render_with_recording(props: &LiveRoomReplayProps, rec: &RecordingDto) -> Element {
    match rec.processing_status.as_str() {
        "available" => render_available(props, rec),
        "pending" | "remuxing" | "uploading" => rsx! {
            div { class: "live-room-replay-processing",
                h2 { "{props.course_title}" }
                p { "Recording is being processed (usually 5-15 min after class ends)." }
                p { class: "muted", "Refresh this page to check again." }
            }
        },
        "failed" => render_failed(props, rec),
        other => rsx! {
            div { class: "form-error", "Unknown recording status: {other}" }
        },
    }
}

fn render_available(props: &LiveRoomReplayProps, rec: &RecordingDto) -> Element {
    let session_id = props.session_id.clone();
    let video_seconds = use_signal(|| 0.0_f64);
    let chat_window = use_signal(Vec::<ChatMessage>::new);

    // 500ms polling effect: reads video.currentTime and drives video_seconds signal.
    let mut video_seconds_for_poll = video_seconds;
    use_effect(move || {
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                loop {
                    if let Some(win) = web_sys::window() {
                        if let Some(doc) = win.document() {
                            if let Some(el) = doc.get_element_by_id("live-room-replay-video") {
                                use wasm_bindgen::JsCast;
                                if let Ok(media) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                                    let t = media.current_time();
                                    video_seconds_for_poll.set(t);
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
            let _ = video_seconds_for_poll;
        }
    });

    let cx = api::use_api();
    let session_id_for_effect = session_id.clone();
    let cx_for_effect = cx.clone();
    use_effect(move || {
        #[cfg(target_arch = "wasm32")]
        {
            let secs = *video_seconds.read();
            // Bucket at 30s boundaries to limit refetch frequency.
            let _bucket = (secs / 30.0) as i64;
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

    rsx! {
        div { class: "live-room-replay",
            div { class: "replay-video-pane live-room-stage",
                h2 { "{props.course_title}" }
                video {
                    id: "live-room-replay-video",
                    src: "{url}",
                    controls: true,
                    playsinline: true,
                    class: "replay-video",
                }
            }
            div { class: "replay-chat-pane",
                LiveRoomChat {
                    messages: chat_window.read().clone(),
                    is_teacher: false,
                    on_send: move |_b: String| {},
                    on_delete: move |_id: String| {},
                }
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
        div { class: "live-room-replay-failed",
            h2 { "Recording failed to process" }
            if is_teacher {
                p { class: "muted", "{err_text}" }
                Button {
                    label: "Retry processing".to_string(),
                    variant: design_system::ButtonVariant::Primary,
                    on_click: on_retry,
                }
            } else {
                p { "Please ask your instructor to retry the recording." }
            }
        }
    }
}
