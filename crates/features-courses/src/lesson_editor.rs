// crates/features-courses/src/lesson_editor.rs
use design_system::{Button, ButtonVariant, Input, MarkdownEditor, Select, SelectOption};
use dioxus::prelude::*;

use crate::lesson_files_editor::LessonFilesEditor;
use crate::lesson_video_editor::LessonVideoEditor;

#[derive(Clone, PartialEq)]
pub struct UnscheduledSession {
    pub id: String,
    pub label: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct LessonEditorProps {
    pub lesson_id: String,
    pub r#type: String,
    pub title: String,
    pub body_md: String,
    pub linked_session_id: Option<String>,
    pub linked_video_asset_id: Option<String>,
    pub available_sessions: Vec<UnscheduledSession>,
    pub on_save: EventHandler<SaveLessonRequest>,
    pub on_video_uploaded: EventHandler<String>, // (asset_id)
}

#[derive(Clone, PartialEq, Debug)]
pub struct SaveLessonRequest {
    pub lesson_id: String,
    pub title: String,
    pub body_md: Option<String>,
    pub linked_session_id: Option<String>,
}

#[component]
pub fn LessonEditor(props: LessonEditorProps) -> Element {
    let mut title = use_signal(|| props.title.clone());
    let mut body = use_signal(|| props.body_md.clone());
    let mut linked = use_signal(|| props.linked_session_id.clone());
    let r#type = props.r#type.clone();

    let do_save = {
        let on_save = props.on_save.clone();
        let lesson_id = props.lesson_id.clone();
        let r#type = r#type.clone();
        move |_| {
            let body_md = if r#type == "rich_text" {
                Some(body.read().clone())
            } else {
                None
            };
            let linked_session_id = if r#type == "live_session" {
                linked.read().clone()
            } else {
                None
            };
            on_save.call(SaveLessonRequest {
                lesson_id: lesson_id.clone(),
                title: title.read().clone(),
                body_md,
                linked_session_id,
            });
        }
    };

    rsx! {
        div { class: "lesson-editor",
            div { class: "field",
                label { "Title" }
                Input {
                    value: title.read().clone(),
                    placeholder: "Lesson title".to_string(),
                    input_type: "text".to_string(),
                    disabled: false,
                    on_input: move |v| title.set(v),
                }
            }
            match r#type.as_str() {
                "rich_text" => rsx! {
                    div { class: "field",
                        label { "Content (markdown)" }
                        MarkdownEditor {
                            value: body.read().clone(),
                            on_change: move |v| body.set(v),
                            disabled: false,
                        }
                    }
                },
                "live_session" => rsx! {
                    div { class: "field",
                        label { "Linked live session" }
                        Select {
                            value: linked.read().clone().unwrap_or_default(),
                            options: {
                                let mut opts = vec![SelectOption { value: String::new(), label: "— pick a session —".to_string() }];
                                for s in &props.available_sessions {
                                    opts.push(SelectOption { value: s.id.clone(), label: s.label.clone() });
                                }
                                opts
                            },
                            on_change: move |v: String| linked.set(if v.is_empty() { None } else { Some(v) }),
                        }
                    }
                },
                "video" => rsx! {
                    LessonVideoEditor {
                        lesson_id: props.lesson_id.clone(),
                        current_video_asset_id: props.linked_video_asset_id.clone(),
                        on_uploaded: props.on_video_uploaded.clone(),
                    }
                },
                "file_bundle" => rsx! {
                    LessonFilesEditor {
                        lesson_id: props.lesson_id.clone(),
                    }
                },
                _ => rsx! { p { "Unknown lesson type: {r#type}" } },
            }
            div { class: "actions",
                Button {
                    label: "Save".to_string(),
                    variant: ButtonVariant::Primary,
                    on_click: do_save,
                }
            }
        }
    }
}
