// crates/features-courses/src/assignment_detail.rs
//! Single-assignment view. Students see their submission card; teachers see
//! the link to the grading table.

use crate::api::{self, ApiContext};
use dioxus::prelude::*;

#[derive(Clone, Props, PartialEq)]
pub struct AssignmentDetailProps {
    pub api: ApiContext,
    pub assignment_id: String,
    pub course_slug: String,
    pub current_user_id: String,
    pub is_teacher: bool,
}

pub fn AssignmentDetail(props: AssignmentDetailProps) -> Element {
    let api = props.api.clone();
    let aid = props.assignment_id.clone();
    let assignment = use_resource(move || {
        let api = api.clone();
        let aid = aid.clone();
        async move { api::get_assignment(&api, &aid).await }
    });

    rsx! {
        div { class: "assignment-detail assignment-shell motion-page",
            match &*assignment.read_unchecked() {
                Some(Ok(a)) => rsx! {
                    h1 { "{a.title}" }
                    p { class: "instructions", "{a.instructions_md}" }
                    if a.status == "draft" && props.is_teacher {
                        p { class: "badge badge--draft", "DRAFT — not yet visible to students" }
                    }
                    if let Some(due) = a.due_at.as_ref() {
                        p { class: "due", "Due: {due}" }
                    }
                    if props.is_teacher {
                        a {
                            href: format!("/courses/{}/assignments/{}/grade",
                                          props.course_slug, props.assignment_id),
                            class: "btn",
                            "View submissions"
                        }
                    } else {
                        crate::submission_form::SubmissionForm {
                            api: props.api.clone(),
                            assignment: a.clone(),
                        }
                    }
                },
                Some(Err(e)) => rsx! { div { class: "system-state system-state--error", "{e}" } },
                None => rsx! {
                    div { class: "system-state system-state--loading",
                        div { class: "skeleton-line" }
                        div { class: "skeleton-line" }
                    }
                },
            }
        }
    }
}
