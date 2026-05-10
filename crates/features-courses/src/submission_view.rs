// crates/features-courses/src/submission_view.rs
//! Read-only single-submission display. Hides grade fields when
//! released_at is null and viewer is the student (server already filters).

use crate::api::SubmissionDto;
use dioxus::prelude::*;

#[derive(Clone, Props, PartialEq)]
pub struct SubmissionViewProps {
    pub submission: SubmissionDto,
}

pub fn SubmissionView(props: SubmissionViewProps) -> Element {
    let s = &props.submission;
    rsx! {
        div { class: "submission-view",
            p { class: "status", "Status: {s.status}" }
            if let Some(text) = s.text_answer.as_ref() {
                section { class: "answer",
                    h3 { "Answer" }
                    p { "{text}" }
                }
            }
            if !s.attachment_asset_ids.is_empty() {
                section { class: "attachments",
                    h3 { "Attachments" }
                    ul {
                        for id in s.attachment_asset_ids.iter() {
                            li { key: "{id}", "{id}" }
                        }
                    }
                }
            }
            if s.released_at.is_some() {
                section { class: "grade-block",
                    h3 { "Grade" }
                    if let Some(n) = s.numeric_grade { p { "Numeric: {n}" } }
                    if let Some(l) = s.letter_grade.as_ref() { p { "Letter: {l}" } }
                    if let Some(p) = s.passed { p { "Pass: {p}" } }
                    if let Some(fb) = s.student_visible_feedback.as_ref() {
                        p { class: "feedback", "Feedback: {fb}" }
                    }
                }
            }
        }
    }
}
