// crates/features-courses/src/assignment_editor.rs
//! Create/edit form for assignments. Teacher only.

use crate::api::{self, ApiContext, AssignmentDto, CreateAssignmentBody, PatchAssignmentBody};
use crate::file_picker::{validation, FilePicker};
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
    use_context_provider(|| props.api.clone());
    let mut title = use_signal(|| {
        initial
            .as_ref()
            .map(|a| a.title.clone())
            .unwrap_or_default()
    });
    let mut instructions = use_signal(|| {
        initial
            .as_ref()
            .map(|a| a.instructions_md.clone())
            .unwrap_or_default()
    });
    let mut grading_mode = use_signal(|| {
        initial
            .as_ref()
            .map(|a| a.grading_mode.clone())
            .unwrap_or_else(|| "numeric".into())
    });
    let mut max_points = use_signal(|| initial.as_ref().and_then(|a| a.max_points).unwrap_or(100));
    let mut allow_late = use_signal(|| initial.as_ref().map(|a| a.allow_late).unwrap_or(true));
    let mut lock_on_submit =
        use_signal(|| initial.as_ref().map(|a| a.lock_on_submit).unwrap_or(false));
    let mut accepts_text = use_signal(|| initial.as_ref().map(|a| a.accepts_text).unwrap_or(true));
    let mut accepts_files =
        use_signal(|| initial.as_ref().map(|a| a.accepts_files).unwrap_or(true));
    let mut release_mode = use_signal(|| {
        initial
            .as_ref()
            .map(|a| a.release_mode.clone())
            .unwrap_or_else(|| "instant".into())
    });
    let mut attachment_asset_ids = use_signal(|| {
        initial
            .as_ref()
            .map(|a| a.attachment_asset_ids.clone())
            .unwrap_or_default()
    });
    let mut error: Signal<Option<String>> = use_signal(|| None);
    let mut saving = use_signal(|| false);

    let api = props.api.clone();
    let course_id = props.course_id.clone();
    let course_slug = props.course_slug.clone();
    let existing_assignment_id = initial.as_ref().map(|a| a.id.clone());

    let save_api = api.clone();
    let on_save = move |_| {
        let api = save_api.clone();
        let course_id = course_id.clone();
        let course_slug = course_slug.clone();
        spawn(async move {
            saving.set(true);
            let title_v = title.read().clone();
            let instructions_v = instructions.read().clone();
            let grading_mode_v = grading_mode.read().clone();
            let release_mode_v = release_mode.read().clone();
            let max_points_v = if grading_mode_v == "numeric" {
                Some(*max_points.read())
            } else {
                None
            };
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
                        let _ = win
                            .location()
                            .set_href(&format!("/courses/{course_slug}/assignments/{}", a.id));
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = (a, course_slug);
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

            fieldset {
                legend { "Reference attachments" }
                if let Some(assignment_id) = existing_assignment_id.clone() {
                    FilePicker {
                        purpose: "attachment".to_string(),
                        linked_entity_type: "assignment_attachment".to_string(),
                        linked_entity_id: assignment_id.clone(),
                        allowed_types: validation::ATTACHMENT_TYPES.iter().map(|s| s.to_string()).collect(),
                        max_size_bytes: validation::ATTACHMENT_MAX,
                        on_uploaded: {
                            let api = api.clone();
                            move |asset_id: String| {
                                let api = api.clone();
                                let assignment_id = assignment_id.clone();
                                spawn(async move {
                                    let mut candidate_ids = attachment_asset_ids.read().clone();
                                    if !candidate_ids.iter().any(|id| id == &asset_id) {
                                        candidate_ids.push(asset_id);
                                    }

                                    let body = PatchAssignmentBody {
                                        attachment_asset_ids: Some(candidate_ids.clone()),
                                    };
                                    match api::patch_assignment(&api, &assignment_id, &body).await {
                                        Ok(_) => {
                                            attachment_asset_ids.set(candidate_ids);
                                            error.set(None);
                                        }
                                        Err(e) => error.set(Some(format!("{e}"))),
                                    }
                                });
                            }
                        },
                        button_label: "Attach reference file".to_string(),
                    }
                } else {
                    p { class: "muted", "Save the assignment draft before attaching reference files." }
                }
                if !attachment_asset_ids.read().is_empty() {
                    ul {
                        for asset_id in attachment_asset_ids.read().iter() {
                            li { key: "{asset_id}", "{asset_id}" }
                        }
                    }
                }
            }

            if let Some(err) = error.read().as_ref() { p { class: "error", "{err}" } }
            button { disabled: *saving.read(), onclick: on_save,
                if *saving.read() { "Saving..." } else { "Save draft" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_api() -> ApiContext {
        ApiContext {
            base_url: "http://localhost:8080".into(),
            id_token: String::new(),
        }
    }

    fn assignment() -> AssignmentDto {
        AssignmentDto {
            id: "assignment-1".into(),
            course_id: "course-1".into(),
            lesson_id: None,
            title: "Essay".into(),
            instructions_md: "Write two pages.".into(),
            grading_mode: "numeric".into(),
            max_points: Some(100),
            allow_late: true,
            lock_on_submit: false,
            accepts_text: true,
            accepts_files: true,
            release_mode: "instant".into(),
            attachment_asset_ids: vec!["asset-1".into()],
            due_at: None,
            status: "draft".into(),
            published_at: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn render_with_api_context(initial: Option<AssignmentDto>) -> String {
        let mut dom = VirtualDom::new_with_props(
            move |props: AssignmentEditorProps| {
                use_context_provider::<Signal<ApiContext>>(|| Signal::new(fake_api()));
                rsx! { AssignmentEditor {
                    api: props.api.clone(),
                    course_slug: props.course_slug.clone(),
                    course_id: props.course_id.clone(),
                    initial: props.initial.clone(),
                } }
            },
            AssignmentEditorProps {
                api: fake_api(),
                course_slug: "math".into(),
                course_id: "course-1".into(),
                initial,
            },
        );
        let _ = dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn saved_assignment_renders_reference_attachment_picker_and_ids() {
        let html = render_with_api_context(Some(assignment()));

        assert!(html.contains("Reference attachments"), "got: {html}");
        assert!(html.contains("ds-file-picker"), "got: {html}");
        assert!(html.contains("asset-1"), "got: {html}");
    }

    #[test]
    fn new_assignment_prompts_to_save_before_attaching_reference_files() {
        let html = render_with_api_context(None);

        assert!(
            html.contains("Save the assignment draft before attaching reference files."),
            "got: {html}"
        );
    }
}
