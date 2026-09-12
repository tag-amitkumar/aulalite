// crates/features-courses/src/submission_grade_modal.rs
//! Inline grade-entry modal. Numeric input + optional letter, OR pass/fail
//! radio (per assignment.grading_mode). When the (numeric) assignment carries a
//! rubric, the numeric field is replaced by per-criterion score inputs whose
//! sum is the grade. Buttons: Save, Save & Release, Save & Return.

use crate::api::{
    self, ApiContext, AssignmentDto, CriterionScoreInput, GradeBody, RubricDto, SubmissionDto,
};
use design_system::{Button, ButtonVariant, Field, FormError, Input, Modal, ModalSize, Radio};
use dioxus::prelude::*;
use std::collections::HashMap;

/// Owned snapshot of the grader's inputs. `GradeBody` borrows its string
/// fields, so the values are collected here first and borrowed via `body()`.
#[derive(Debug, PartialEq)]
struct GradeInputs {
    numeric_grade: Option<f64>,
    letter_grade: Option<String>,
    passed: Option<bool>,
    feedback: Option<String>,
    criteria: Vec<CriterionScoreInput>,
}

impl GradeInputs {
    /// Whether the backend will accept this as a grade at all: numeric mode
    /// needs rubric criteria or a numeric value, pass/fail needs `passed`
    /// (`handlers::submissions::grade` 422s otherwise).
    fn is_gradeable(&self) -> bool {
        !self.criteria.is_empty() || self.numeric_grade.is_some() || self.passed.is_some()
    }

    /// Whether the grader changed anything that is worth persisting before
    /// releasing or returning. Re-sending an unchanged grade is not harmless:
    /// the stored numeric is already post-penalty, so a late submission would be
    /// docked a second time.
    fn differs_from(&self, stored: &SubmissionDto) -> bool {
        !self.criteria.is_empty()
            || self.numeric_grade != stored.numeric_grade
            || self.letter_grade != stored.letter_grade
            || self.passed != stored.passed
            || self.feedback != stored.student_visible_feedback
    }

    /// `Some(self)` when this should be saved before a release/return.
    fn needs_saving(self, stored: &SubmissionDto) -> Option<Self> {
        if self.is_gradeable() && self.differs_from(stored) {
            Some(self)
        } else {
            None
        }
    }

    fn body(&self) -> GradeBody<'_> {
        GradeBody {
            numeric_grade: self.numeric_grade,
            letter_grade: self.letter_grade.as_deref(),
            passed: self.passed,
            student_visible_feedback: self.feedback.as_deref(),
            teacher_only_notes: None,
            criteria: self.criteria.clone(),
        }
    }
}

/// Build the grade payload from what the grader typed. Shared by Save, Release
/// and Return so the three buttons can never persist different things.
///
/// Rubric mode refuses to build a body until at least one criterion has been
/// scored: nothing seeds `criterion_points` from the stored scores, so every
/// criterion would otherwise be sent as `0.0` and the backend would replace an
/// existing breakdown (and the grade derived from it) with zeros.
fn collect_grade_inputs(
    mode: &str,
    rubric: Option<&RubricDto>,
    criterion_points: &HashMap<String, f64>,
    numeric: Option<f64>,
    letter: &str,
    passed: Option<bool>,
    feedback: &str,
) -> Result<GradeInputs, String> {
    let criteria: Vec<CriterionScoreInput> = match rubric {
        Some(r) if mode == "numeric" && !r.criteria.is_empty() => {
            if criterion_points.is_empty() {
                let msg = "Enter a score for each rubric criterion before saving.";
                return Err(msg.to_string());
            }
            r.criteria
                .iter()
                .map(|c| CriterionScoreInput {
                    criterion_id: c.id.clone(),
                    points: criterion_points.get(&c.id).copied().unwrap_or(0.0),
                })
                .collect()
        }
        _ => Vec::new(),
    };

    Ok(GradeInputs {
        // Legacy numeric value only when there is no rubric.
        numeric_grade: if mode == "numeric" && criteria.is_empty() {
            numeric
        } else {
            None
        },
        letter_grade: if mode == "numeric" && !letter.is_empty() {
            Some(letter.to_string())
        } else {
            None
        },
        // The backend rejects numeric and passed together, so pass/fail only.
        passed: if mode == "pass_fail" { passed } else { None },
        feedback: if feedback.is_empty() {
            None
        } else {
            Some(feedback.to_string())
        },
        criteria,
    })
}

/// `collect_grade_inputs` over the modal's live signals.
fn collect_from_signals(
    mode: &str,
    rubric: Option<&RubricDto>,
    criterion_points: Signal<HashMap<String, f64>>,
    numeric: Signal<Option<f64>>,
    letter: Signal<String>,
    passed: Signal<Option<bool>>,
    feedback: Signal<String>,
) -> Result<GradeInputs, String> {
    let points = criterion_points.read().clone();
    let numeric_v = *numeric.read();
    let letter_v = letter.read().clone();
    let passed_v = *passed.read();
    let feedback_v = feedback.read().clone();
    collect_grade_inputs(
        mode,
        rubric,
        &points,
        numeric_v,
        &letter_v,
        passed_v,
        &feedback_v,
    )
}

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

    // Per-criterion points keyed by criterion id, populated as the grader types.
    let criterion_points: Signal<HashMap<String, f64>> = use_signal(HashMap::new);

    let api = props.api.clone();
    let sid = props.submission.id.clone();
    let mode = props.assignment.grading_mode.clone();
    let release_mode = props.assignment.release_mode.clone();
    let max_points = props.assignment.max_points.unwrap_or(0);
    let attempt_number = props.submission.attempt_number;
    let late_penalty_percent = props.assignment.late_penalty_percent;
    let submission_is_late = props.submission.is_late;
    // A late numeric submission on an assignment with a configured penalty will
    // have the penalty applied automatically when the grade is saved/released.
    let penalty_will_apply = mode == "numeric" && submission_is_late && late_penalty_percent > 0;

    // Fetch the assignment's rubric (numeric mode only). `None` => no rubric =>
    // the legacy numeric input is shown. Staff-only endpoint; the grader is
    // already course staff here.
    let rubric_api = api.clone();
    let rubric_aid = props.assignment.id.clone();
    let mode_for_rubric = mode.clone();
    let rubric_res = use_resource(move || {
        let api = rubric_api.clone();
        let aid = rubric_aid.clone();
        let mode = mode_for_rubric.clone();
        async move {
            if mode == "numeric" {
                api::get_assignment_rubric(&api, &aid).await
            } else {
                Ok(None)
            }
        }
    });
    let rubric: Option<RubricDto> = match &*rubric_res.read_unchecked() {
        Some(Ok(r)) => r.clone(),
        _ => None,
    };
    let use_rubric = rubric.is_some();

    // Live rubric total (sum of entered per-criterion points).
    let rubric_total: f64 = {
        let pts = criterion_points.read();
        rubric
            .as_ref()
            .map(|r| {
                r.criteria
                    .iter()
                    .map(|c| pts.get(&c.id).copied().unwrap_or(0.0))
                    .sum()
            })
            .unwrap_or(0.0)
    };

    let on_close_save = props.on_close;
    let api_save = api.clone();
    let sid_save = sid.clone();
    let mode_save = mode.clone();
    let rubric_save = rubric.clone();
    let on_save = move |_| {
        let api = api_save.clone();
        let sid = sid_save.clone();
        let on_close = on_close_save;
        let inputs = match collect_from_signals(
            &mode_save,
            rubric_save.as_ref(),
            criterion_points,
            numeric,
            letter,
            passed,
            feedback,
        ) {
            Ok(inputs) => inputs,
            Err(msg) => {
                error.set(Some(msg));
                return;
            }
        };
        spawn(async move {
            match api::grade_submission(&api, &sid, &inputs.body()).await {
                Ok(_) => on_close.call(()),
                Err(e) => error.set(Some(format!("{e}"))),
            }
        });
    };

    let on_close_release = props.on_close;
    let api_release = api.clone();
    let sid_release = sid.clone();
    let mode_release = mode.clone();
    let rubric_release = rubric.clone();
    let stored_release = props.submission.clone();
    // Release persists edits first: without it whatever the grader just typed is
    // dropped and the *previously stored* grade is what reaches the student.
    // Nothing is re-sent when nothing changed (see `needs_saving`).
    let on_save_release = move |_| {
        let api = api_release.clone();
        let sid = sid_release.clone();
        let on_close = on_close_release;
        let pending = collect_from_signals(
            &mode_release,
            rubric_release.as_ref(),
            criterion_points,
            numeric,
            letter,
            passed,
            feedback,
        )
        .ok()
        .and_then(|inputs| inputs.needs_saving(&stored_release));
        spawn(async move {
            if let Some(inputs) = pending.as_ref() {
                if let Err(e) = api::grade_submission(&api, &sid, &inputs.body()).await {
                    error.set(Some(format!("{e}")));
                    return;
                }
            }
            if let Err(e) = api::release_submission(&api, &sid).await {
                error.set(Some(format!("{e}")));
            } else {
                on_close.call(());
            }
        });
    };

    let on_close_return = props.on_close;
    let api_return = api.clone();
    let sid_return = sid.clone();
    let mode_return = mode.clone();
    let rubric_return = rubric.clone();
    let stored_return = props.submission.clone();
    // Same for Return: an edited grade/feedback is persisted before the
    // submission goes back to the student. A return with no grade entered still
    // works — the grade endpoint refuses a body with no grade value, so there is
    // nothing to save first.
    let on_return = move |_| {
        let api = api_return.clone();
        let sid = sid_return.clone();
        let on_close = on_close_return;
        let pending = collect_from_signals(
            &mode_return,
            rubric_return.as_ref(),
            criterion_points,
            numeric,
            letter,
            passed,
            feedback,
        )
        .ok()
        .and_then(|inputs| inputs.needs_saving(&stored_return));
        spawn(async move {
            if let Some(inputs) = pending.as_ref() {
                if let Err(e) = api::grade_submission(&api, &sid, &inputs.body()).await {
                    error.set(Some(format!("{e}")));
                    return;
                }
            }
            if let Err(e) = api::return_submission(&api, &sid).await {
                error.set(Some(format!("{e}")));
            } else {
                on_close.call(());
            }
        });
    };

    let on_close_cancel = props.on_close;
    let on_close_modal = props.on_close;

    rsx! {
        Modal {
            open: true,
            size: ModalSize::Medium,
            title: "Grade submission".to_string(),
            on_close: move |_| on_close_modal.call(()),
            p { class: "submission-grade-modal__attempt", "Attempt #{attempt_number}" }
            // The work being graded. Without this the grader has no surface that
            // shows the student's answer or attachments at all.
            section { class: "submission-grade-modal__work",
                crate::submission_view::SubmissionView { submission: props.submission.clone() }
            }
            if penalty_will_apply {
                p { class: "submission-grade-modal__penalty-note",
                    "This submission is late. A {late_penalty_percent}% penalty will be deducted from the numeric grade you enter."
                }
            }
            if mode == "numeric" {
                if use_rubric {
                    {
                        let r = rubric.clone();
                        rsx! {
                            fieldset { class: "submission-grade-modal__rubric",
                                legend { "{r.as_ref().map(|r| r.title.clone()).unwrap_or_default()}" }
                                if let Some(r) = r.as_ref() {
                                    for c in r.criteria.iter() {
                                        {
                                            let cid = c.id.clone();
                                            let cmax = c.max_points;
                                            let current = criterion_points.read().get(&cid).copied().unwrap_or(0.0);
                                            rsx! {
                                                Field {
                                                    label: format!("{} (max {})", c.label, cmax),
                                                    Input {
                                                        value: format!("{current}"),
                                                        input_type: "number".to_string(),
                                                        on_input: move |v: String| {
                                                            if let Ok(n) = v.parse::<f64>() {
                                                                let mut criterion_points = criterion_points;
                                                                let mut map = criterion_points.read().clone();
                                                                map.insert(cid.clone(), n.clamp(0.0, cmax as f64));
                                                                criterion_points.set(map);
                                                            }
                                                        },
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                p { class: "submission-grade-modal__rubric-total",
                                    "Total: {rubric_total} / {max_points}"
                                }
                            }
                        }
                    }
                } else {
                    Field {
                        label: format!("Numeric grade (max {max_points})"),
                        Input {
                            value: format!("{}", numeric.read().unwrap_or(0.0)),
                            input_type: "number".to_string(),
                            on_input: move |v: String| {
                                if let Ok(n) = v.parse::<f64>() { numeric.set(Some(n)); }
                            },
                        }
                    }
                }
                Field {
                    label: "Letter grade (optional)".to_string(),
                    Input {
                        value: letter.read().clone(),
                        input_type: "text".to_string(),
                        on_input: move |v| letter.set(v),
                    }
                }
            } else {
                fieldset { class: "submission-grade-modal__fieldset",
                    legend { "Pass/fail" }
                    label { class: "submission-grade-modal__radio",
                        Radio {
                            checked: matches!(*passed.read(), Some(true)),
                            name: "passed".to_string(),
                            value: "true".to_string(),
                            on_change: move |_| passed.set(Some(true)),
                        }
                        span { "Pass" }
                    }
                    label { class: "submission-grade-modal__radio",
                        Radio {
                            checked: matches!(*passed.read(), Some(false)),
                            name: "passed".to_string(),
                            value: "false".to_string(),
                            on_change: move |_| passed.set(Some(false)),
                        }
                        span { "Fail" }
                    }
                }
            }
            Field {
                label: "Feedback (visible to student after release)".to_string(),
                for_id: "submission-feedback".to_string(),
                textarea {
                    id: "submission-feedback",
                    name: "feedback",
                    "aria-describedby": "submission-feedback-description",
                    class: "ds-input",
                    rows: 4,
                    value: "{feedback}",
                    oninput: move |e| feedback.set(e.value()),
                }
            }

            FormError { message: error.read().clone() }

            div { class: "modal-actions",
                Button {
                    label: "Save grade".to_string(),
                    variant: ButtonVariant::Primary,
                    on_click: on_save,
                }
                if release_mode == "manual" {
                    Button {
                        label: "Release grade".to_string(),
                        variant: ButtonVariant::Primary,
                        on_click: on_save_release,
                    }
                }
                Button {
                    label: "Return for resubmit".to_string(),
                    variant: ButtonVariant::Secondary,
                    on_click: on_return,
                }
                Button {
                    label: "Cancel".to_string(),
                    variant: ButtonVariant::Ghost,
                    on_click: move |_| on_close_cancel.call(()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::RubricCriterionDto;

    fn rubric() -> RubricDto {
        RubricDto {
            id: "rubric-1".into(),
            course_id: "course-1".into(),
            assignment_id: "assignment-1".into(),
            title: "Essay rubric".into(),
            criteria: vec![
                RubricCriterionDto {
                    id: "c1".into(),
                    label: "Structure".into(),
                    max_points: 10,
                    sort_order: 0,
                },
                RubricCriterionDto {
                    id: "c2".into(),
                    label: "Argument".into(),
                    max_points: 10,
                    sort_order: 1,
                },
            ],
        }
    }

    #[test]
    fn rubric_grade_with_no_entered_scores_is_refused() {
        let err = collect_grade_inputs(
            "numeric",
            Some(&rubric()),
            &HashMap::new(),
            Some(18.0),
            "",
            None,
            "",
        )
        .unwrap_err();
        assert!(err.contains("rubric criterion"), "got: {err}");
    }

    #[test]
    fn rubric_grade_sends_every_criterion_once_any_is_scored() {
        let mut points = HashMap::new();
        points.insert("c1".to_string(), 8.0);
        let inputs = collect_grade_inputs(
            "numeric",
            Some(&rubric()),
            &points,
            Some(18.0),
            "B",
            None,
            "Nice work",
        )
        .expect("rubric inputs");
        assert_eq!(inputs.criteria.len(), 2);
        assert_eq!(inputs.criteria[0].criterion_id, "c1");
        assert_eq!(inputs.criteria[0].points, 8.0);
        assert_eq!(inputs.criteria[1].points, 0.0);
        // The legacy numeric field stays empty on the rubric path; the backend
        // sums the criteria instead.
        assert_eq!(inputs.numeric_grade, None);
        assert_eq!(inputs.letter_grade.as_deref(), Some("B"));
        assert_eq!(inputs.feedback.as_deref(), Some("Nice work"));
    }

    /// Numeric mode, no rubric, no letter grade — the common case.
    fn numeric_inputs(value: Option<f64>, feedback: &str) -> GradeInputs {
        collect_grade_inputs("numeric", None, &HashMap::new(), value, "", None, feedback)
            .expect("numeric inputs")
    }

    #[test]
    fn numeric_grade_without_rubric_sends_the_typed_value() {
        let inputs = numeric_inputs(Some(72.5), "");
        assert!(inputs.criteria.is_empty());
        assert_eq!(inputs.numeric_grade, Some(72.5));
        assert_eq!(inputs.letter_grade, None);
        assert_eq!(inputs.passed, None);
        assert_eq!(inputs.feedback, None);
    }

    #[test]
    fn pass_fail_keeps_passed_and_drops_numeric_and_letter() {
        let inputs = collect_grade_inputs(
            "pass_fail",
            None,
            &HashMap::new(),
            Some(50.0),
            "A",
            Some(true),
            "",
        )
        .expect("pass/fail inputs");
        assert_eq!(inputs.numeric_grade, None);
        assert_eq!(inputs.letter_grade, None);
        assert_eq!(inputs.passed, Some(true));
    }

    fn stored() -> SubmissionDto {
        SubmissionDto {
            id: "submission-1".into(),
            assignment_id: "assignment-1".into(),
            course_id: "course-1".into(),
            student_user_id: "student-1".into(),
            status: "graded".into(),
            text_answer: Some("My essay".into()),
            attachment_asset_ids: Vec::new(),
            submitted_at: Some("2026-01-10T10:00:00Z".into()),
            is_late: true,
            attempt_number: 1,
            applied_late_penalty_percent: Some(10),
            numeric_grade: Some(18.0),
            letter_grade: None,
            passed: None,
            student_visible_feedback: Some("Solid".into()),
            graded_at: Some("2026-01-11T10:00:00Z".into()),
            released_at: None,
            created_at: "2026-01-09T10:00:00Z".into(),
            updated_at: "2026-01-11T10:00:00Z".into(),
        }
    }

    #[test]
    fn unchanged_inputs_are_not_re_saved_before_release() {
        // Reopening a graded submission seeds the modal from the stored values;
        // re-sending them would dock the late penalty a second time.
        let inputs = numeric_inputs(Some(18.0), "Solid");
        assert!(inputs.is_gradeable());
        assert!(!inputs.differs_from(&stored()));
        assert!(inputs.needs_saving(&stored()).is_none());
    }

    #[test]
    fn edited_feedback_is_saved_before_release() {
        let inputs = numeric_inputs(Some(18.0), "Solid, but cite your sources");
        assert!(inputs.differs_from(&stored()));
        assert!(inputs.needs_saving(&stored()).is_some());
    }

    #[test]
    fn a_return_with_nothing_graded_has_nothing_to_save() {
        let ungraded = SubmissionDto {
            status: "submitted".into(),
            numeric_grade: None,
            student_visible_feedback: None,
            graded_at: None,
            ..stored()
        };
        let inputs = numeric_inputs(None, "Redo this");
        assert!(!inputs.is_gradeable());
        assert!(inputs.needs_saving(&ungraded).is_none());
    }
}
