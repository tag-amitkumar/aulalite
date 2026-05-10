// crates/features-courses/src/assignment_editor.rs
//! Create/edit form for assignments. Teacher only.

use crate::api::{self, ApiContext, AssignmentDto, CreateAssignmentBody};
use dioxus::prelude::*;

#[derive(Clone, Props, PartialEq)]
pub struct AssignmentEditorProps {
    pub api: ApiContext,
    pub course_slug: String,
    pub course_id: String,
    pub initial: Option<AssignmentDto>,
}

pub fn AssignmentEditor(props: AssignmentEditorProps) -> Element {
    let initial = props.initial.clone();
    let mut title = use_signal(|| initial.as_ref().map(|a| a.title.clone()).unwrap_or_default());
    let mut instructions = use_signal(|| initial.as_ref().map(|a| a.instructions_md.clone()).unwrap_or_default());
    let mut grading_mode = use_signal(|| initial.as_ref().map(|a| a.grading_mode.clone()).unwrap_or_else(|| "numeric".into()));
    let mut max_points = use_signal(|| initial.as_ref().and_then(|a| a.max_points).unwrap_or(100));
    let mut allow_late = use_signal(|| initial.as_ref().map(|a| a.allow_late).unwrap_or(true));
    let mut lock_on_submit = use_signal(|| initial.as_ref().map(|a| a.lock_on_submit).unwrap_or(false));
    let mut accepts_text = use_signal(|| initial.as_ref().map(|a| a.accepts_text).unwrap_or(true));
    let mut accepts_files = use_signal(|| initial.as_ref().map(|a| a.accepts_files).unwrap_or(true));
    let mut release_mode = use_signal(|| initial.as_ref().map(|a| a.release_mode.clone()).unwrap_or_else(|| "instant".into()));
    let mut error: Signal<Option<String>> = use_signal(|| None);
    let mut saving = use_signal(|| false);

    let api = props.api.clone();
    let course_id = props.course_id.clone();
    let course_slug = props.course_slug.clone();

    let on_save = move |_| {
        let api = api.clone();
        let course_id = course_id.clone();
        let course_slug = course_slug.clone();
        spawn(async move {
            saving.set(true);
            let title_v = title.read().clone();
            let instructions_v = instructions.read().clone();
            let grading_mode_v = grading_mode.read().clone();
            let release_mode_v = release_mode.read().clone();
            let max_points_v = if grading_mode_v == "numeric" { Some(*max_points.read()) } else { None };
            let body = CreateAssignmentBody {
                title: &title_v,
                instructions_md: &instructions_v,
                grading_mode: &grading_mode_v,
                max_points: max_points_v,
                lesson_id: None,
                allow_late: *allow_late.read(),
                lock_on_submit: *lock_on_submit.read(),
                accepts_text: *accepts_text.read(),
                accepts_files: *accepts_files.read(),
                release_mode: &release_mode_v,
                due_at: None,
            };
            match api::create_assignment(&api, &course_id, &body).await {
                Ok(a) => {
                    #[cfg(target_arch = "wasm32")]
                    if let Some(win) = web_sys::window() {
                        let _ = win.location().set_href(
                            &format!("/courses/{course_slug}/assignments/{}", a.id),
                        );
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = a;
                }
                Err(e) => error.set(Some(format!("{e}"))),
            }
            saving.set(false);
        });
    };

    rsx! {
        form { class: "assignment-editor", onsubmit: move |e| e.prevent_default(),
            label { "Title" }
            input { value: "{title}", oninput: move |e| title.set(e.value()) }

            label { "Instructions (markdown)" }
            textarea { rows: 6, value: "{instructions}",
                oninput: move |e| instructions.set(e.value()) }

            fieldset {
                legend { "Grading" }
                label {
                    input {
                        r#type: "radio", name: "grading_mode", value: "numeric",
                        checked: grading_mode.read().as_str() == "numeric",
                        oninput: move |_| grading_mode.set("numeric".into()),
                    }
                    "Numeric"
                }
                label {
                    input {
                        r#type: "radio", name: "grading_mode", value: "pass_fail",
                        checked: grading_mode.read().as_str() == "pass_fail",
                        oninput: move |_| grading_mode.set("pass_fail".into()),
                    }
                    "Pass/fail"
                }
                if grading_mode.read().as_str() == "numeric" {
                    label { "Max points" }
                    input {
                        r#type: "number", min: "1", value: "{max_points}",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse() { max_points.set(v); }
                        }
                    }
                }
            }

            fieldset {
                legend { "Submission types" }
                label {
                    input {
                        r#type: "checkbox", checked: *accepts_text.read(),
                        oninput: move |e| accepts_text.set(e.value() == "true"),
                    }
                    "Text"
                }
                label {
                    input {
                        r#type: "checkbox", checked: *accepts_files.read(),
                        oninput: move |e| accepts_files.set(e.value() == "true"),
                    }
                    "Files"
                }
            }

            fieldset {
                legend { "Policies" }
                label {
                    input {
                        r#type: "checkbox", checked: *allow_late.read(),
                        oninput: move |e| allow_late.set(e.value() == "true"),
                    }
                    "Allow late submissions"
                }
                label {
                    input {
                        r#type: "checkbox", checked: *lock_on_submit.read(),
                        oninput: move |e| lock_on_submit.set(e.value() == "true"),
                    }
                    "Lock submission once submitted"
                }
                label {
                    input {
                        r#type: "radio", name: "release_mode", value: "instant",
                        checked: release_mode.read().as_str() == "instant",
                        oninput: move |_| release_mode.set("instant".into()),
                    }
                    "Release grades instantly"
                }
                label {
                    input {
                        r#type: "radio", name: "release_mode", value: "manual",
                        checked: release_mode.read().as_str() == "manual",
                        oninput: move |_| release_mode.set("manual".into()),
                    }
                    "Hold grades for manual release"
                }
            }

            if let Some(err) = error.read().as_ref() { p { class: "error", "{err}" } }
            button { disabled: *saving.read(), onclick: on_save,
                if *saving.read() { "Saving..." } else { "Save draft" } }
        }
    }
}
