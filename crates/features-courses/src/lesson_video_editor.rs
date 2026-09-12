// crates/features-courses/src/lesson_video_editor.rs
use crate::api::{self, fetch_json};
use crate::file_picker::{validation, FilePicker};
use design_system::{Button, ButtonVariant};
use dioxus::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct UrlResponse {
    url: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct LessonVideoEditorProps {
    pub lesson_id: String,
    pub current_video_asset_id: Option<String>,
    pub on_uploaded: EventHandler<String>, // new asset_id
}

#[component]
pub fn LessonVideoEditor(props: LessonVideoEditorProps) -> Element {
    let mut replacing = use_signal(|| false);

    let asset_present = props.current_video_asset_id.is_some() && !*replacing.read();
    // Empty only when `asset_present` is false, in which case it is never read.
    let current_asset_id = props.current_video_asset_id.clone().unwrap_or_default();

    rsx! {
        div { class: "lesson-video-editor",
            if asset_present {
                LessonVideoPreview {
                    key: "{current_asset_id}",
                    asset_id: current_asset_id.clone(),
                    on_replace: move |_| replacing.set(true),
                }
            } else {
                FilePicker {
                    purpose: "video".to_string(),
                    linked_entity_type: "lesson".to_string(),
                    linked_entity_id: props.lesson_id.clone(),
                    allowed_types: validation::VIDEO_TYPES.iter().map(|s| s.to_string()).collect(),
                    max_size_bytes: validation::VIDEO_MAX,
                    on_uploaded: move |asset_id: String| {
                        replacing.set(false);
                        props.on_uploaded.call(asset_id);
                    },
                    button_label: "Upload video".to_string(),
                }
            }
        }
    }
}

/// The preview lives in its own component so its `use_resource` is unconditional
/// inside its own scope. Sitting in the `if asset_present` branch of the parent
/// it silently reused the *previous* asset's presigned URL after a replace: the
/// hook slot's type matched, so the old resource was handed back, and nothing
/// reactive was read inside the future to make it re-run.
#[component]
fn LessonVideoPreview(asset_id: String, on_replace: EventHandler<()>) -> Element {
    let cx = api::use_api();
    let url_resource = use_resource(use_reactive!(|asset_id| {
        let cx = cx.clone();
        async move {
            let path = format!("/v1/file-assets/{asset_id}/url");
            fetch_json::<UrlResponse>(&cx, "GET", &path, None::<&()>)
                .await
                .map(|r| r.url)
        }
    }));

    match &*url_resource.read_unchecked() {
        Some(Ok(url)) => rsx! {
            video { controls: true, src: "{url}", class: "lesson-video" }
            Button {
                label: "Replace video".to_string(),
                variant: ButtonVariant::Secondary,
                on_click: move |_| on_replace.call(()),
            }
        },
        Some(Err(_)) => rsx! {
            div { class: "form-error", "Couldn't load video." }
            Button {
                label: "Replace video".to_string(),
                variant: ButtonVariant::Secondary,
                on_click: move |_| on_replace.call(()),
            }
        },
        None => rsx! { div { "Loading…" } },
    }
}
