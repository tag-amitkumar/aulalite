// crates/features-courses/src/submission_grade_modal.rs
//! Inline grade-entry modal. Numeric input + optional letter, OR pass/fail
//! radio (per assignment.grading_mode). Buttons: Save, Save & Release, Save & Return.

use crate::api::{self, ApiContext, AssignmentDto, GradeBody, SubmissionDto};
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct SubmissionGradeModalProps {
    pub api: ApiContext,
    pub assignment: AssignmentDto,
    pub submission: SubmissionDto,
    pub on_close: EventHandler<()>,
}

pub fn SubmissionGradeModal(props: SubmissionGradeModalProps) -> Element {
    let mut numeric: Signal<Option<f64>> = use_signal(|| props.submission.numeric_grade);
    let mut letter: Signal<String> =
        use_signal(|| props.submission.letter_grade.clone().unwrap_or_default());
    let mut passed: Signal<Option<bool>> = use_signal(|| props.submission.passed);
    let mut feedback: Signal<String> = use_signal(|| {
        props
            .submission
            .student_visible_feedback
            .clone()
            .unwrap_or_default()
    });
    let mut error: Signal<Option<String>> = use_signal(|| None);

    let api = props.api.clone();
    let sid = props.submission.id.clone();
    let mode = props.assignment.grading_mode.clone();
    let release_mode = props.assignment.release_mode.clone();
    let max_points = props.assignment.max_points.unwrap_or(0);

    let on_close_save = props.on_close.clone();
    let api_save = api.clone();
    let sid_save = sid.clone();
    let mode_save = mode.clone();
    let on_save = move |_| {
        let api = api_save.clone();
        let sid = sid_save.clone();
        let mode = mode_save.clone();
        let on_close = on_close_save.clone();
        spawn(async move {
            let n = if mode == "numeric" {
                *numeric.read()
            } else {
                None
            };
            let l = if mode == "numeric" {
                let s = letter.read().clone();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            } else {
                None
            };
            let p = if mode == "pass_fail" {
                *passed.read()
            } else {
                None
            };
            let fb = feedback.read().clone();
            let body = GradeBody {
                numeric_grade: n,
                letter_grade: l.as_deref(),
                passed: p,
                student_visible_feedback: if fb.is_empty() {
                    None
                } else {
                    Some(fb.as_str())
                },
                teacher_only_notes: None,
            };
            match api::grade_submission(&api, &sid, &body).await {
                Ok(_) => on_close.call(()),
                Err(e) => error.set(Some(format!("{e}"))),
            }
        });
    };

    let on_close_release = props.on_close.clone();
    let api_release = api.clone();
    let sid_release = sid.clone();
    let on_save_release = move |_| {
        let api = api_release.clone();
        let sid = sid_release.clone();
        let on_close = on_close_release.clone();
        spawn(async move {
            if let Err(e) = api::release_submission(&api, &sid).await {
                error.set(Some(format!("{e}")));
            } else {
                on_close.call(());
            }
        });
    };

    let on_close_return = props.on_close.clone();
    let api_return = api.clone();
    let sid_return = sid.clone();
    let on_return = move |_| {
        let api = api_return.clone();
        let sid = sid_return.clone();
        let on_close = on_close_return.clone();
        spawn(async move {
            if let Err(e) = api::return_submission(&api, &sid).await {
                error.set(Some(format!("{e}")));
            } else {
                on_close.call(());
            }
        });
    };

    let on_close_cancel = props.on_close.clone();
    let on_close_backdrop = props.on_close.clone();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close_backdrop.call(()),
            div { class: "modal", onclick: move |e| e.stop_propagation(),
                h3 { "Grade submission" }
                if mode == "numeric" {
                    label { "Numeric grade (max {max_points})" }
                    input {
                        r#type: "number",
                        value: "{numeric.read().unwrap_or(0.0)}",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse::<f64>() { numeric.set(Some(v)); }
                        }
                    }
                    label { "Letter grade (optional)" }
                    input {
                        value: "{letter}",
                        oninput: move |e| letter.set(e.value()),
                    }
                } else {
                    fieldset {
                        legend { "Pass/fail" }
                        label {
                            input {
                                r#type: "radio", name: "passed", value: "true",
                                checked: matches!(*passed.read(), Some(true)),
                                oninput: move |_| passed.set(Some(true)),
                            }
                            "Pass"
                        }
                        label {
                            input {
                                r#type: "radio", name: "passed", value: "false",
                                checked: matches!(*passed.read(), Some(false)),
                                oninput: move |_| passed.set(Some(false)),
                            }
                            "Fail"
                        }
                    }
                }
                label { "Feedback (visible to student after release)" }
                textarea { rows: 4, value: "{feedback}",
                    oninput: move |e| feedback.set(e.value()) }

                if let Some(e) = error.read().as_ref() { p { class: "error", "{e}" } }
                div { class: "modal-actions",
                    button { onclick: on_save, "Save grade" }
                    if release_mode == "manual" {
                        button { class: "btn-primary", onclick: on_save_release,
                            "Release grade" }
                    }
                    button { onclick: on_return, "Return for resubmit" }
                    button { onclick: move |_| on_close_cancel.call(()), "Cancel" }
                }
            }
        }
    }
}
