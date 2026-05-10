// crates/features-courses/src/submissions_grading_table.rs
//! Teacher-only table listing all submissions for an assignment.

use crate::api::{self, ApiContext, AssignmentDto, SubmissionDto};
use dioxus::prelude::*;

#[derive(Clone, Props, PartialEq)]
pub struct SubmissionsGradingTableProps {
    pub api: ApiContext,
    pub assignment: AssignmentDto,
}

pub fn SubmissionsGradingTable(props: SubmissionsGradingTableProps) -> Element {
    let api = props.api.clone();
    let aid = props.assignment.id.clone();
    let submissions = use_resource(move || {
        let api = api.clone();
        let aid = aid.clone();
        async move { api::list_assignment_submissions(&api, &aid).await }
    });

    let mut selected: Signal<Option<SubmissionDto>> = use_signal(|| None);

    rsx! {
        div { class: "submissions-grading-table",
            h2 { "Submissions: {props.assignment.title}" }
            match &*submissions.read_unchecked() {
                Some(Ok(rows)) => rsx! {
                    table {
                        thead { tr {
                            th { "Student" }
                            th { "Status" }
                            th { "Submitted" }
                            th { "Late?" }
                            th { "Grade" }
                            th { "Released?" }
                        } }
                        tbody {
                            for s in rows.iter() {
                                tr { key: "{s.id}",
                                    onclick: {
                                        let s_clone = s.clone();
                                        move |_| selected.set(Some(s_clone.clone()))
                                    },
                                    td { "{s.student_user_id}" }
                                    td { "{s.status}" }
                                    td { "{s.submitted_at.clone().unwrap_or_default()}" }
                                    td { if s.is_late { "LATE" } else { "" } }
                                    td {
                                        if let Some(n) = s.numeric_grade { "{n}" }
                                        else if let Some(p) = s.passed { if p { "PASS" } else { "FAIL" } }
                                        else { "—" }
                                    }
                                    td { if s.released_at.is_some() { "yes" } else { "no" } }
                                }
                            }
                        }
                    }
                },
                Some(Err(e)) => rsx! { p { class: "error", "{e}" } },
                None => rsx! { p { "Loading..." } },
            }
            if let Some(s) = selected.read().clone() {
                crate::submission_grade_modal::SubmissionGradeModal {
                    api: props.api.clone(),
                    assignment: props.assignment.clone(),
                    submission: s,
                    on_close: move |_| selected.set(None),
                }
            }
        }
    }
}
