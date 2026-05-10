// crates/features-courses/src/assignment_list.rs
//! Course-level list of assignments. Teachers see drafts + published;
//! students see published only.

use crate::api::{self, ApiContext, AssignmentDto};
use dioxus::prelude::*;

#[derive(Clone, Props, PartialEq)]
pub struct AssignmentListProps {
    pub api: ApiContext,
    pub course_slug: String,
    pub course_id: String,
    pub is_teacher: bool,
}

pub fn AssignmentList(props: AssignmentListProps) -> Element {
    let course_id = props.course_id.clone();
    let api = props.api.clone();
    let is_teacher = props.is_teacher;

    let assignments = use_resource(move || {
        let api = api.clone();
        let course_id = course_id.clone();
        async move {
            api::list_course_assignments(&api, &course_id, is_teacher).await
        }
    });

    rsx! {
        div { class: "assignment-list",
            h2 { "Assignments" }
            if props.is_teacher {
                a {
                    href: format!("/courses/{}/assignments/new", props.course_slug),
                    class: "btn btn-primary",
                    "New assignment"
                }
            }
            match &*assignments.read_unchecked() {
                Some(Ok(items)) if items.is_empty() => rsx! { p { "No assignments yet." } },
                Some(Ok(items)) => rsx! {
                    ul { class: "assignment-list__items",
                        for a in items.iter() {
                            { render_row(props.course_slug.clone(), a) }
                        }
                    }
                },
                Some(Err(e)) => rsx! { p { class: "error", "{e}" } },
                None => rsx! { p { "Loading..." } },
            }
        }
    }
}

fn render_row(course_slug: String, a: &AssignmentDto) -> Element {
    let id = a.id.clone();
    let title = a.title.clone();
    let due = a.due_at.clone().unwrap_or_default();
    let status_class = format!("badge badge--{}", a.status);
    let status = a.status.clone();
    rsx! {
        li { key: "{id}", class: "assignment-list__row",
            a { href: format!("/courses/{course_slug}/assignments/{id}"), "{title}" }
            span { class: "{status_class}", "{status}" }
            if !due.is_empty() { span { class: "due", "due {due}" } }
        }
    }
}
