// crates/shell-web/src/routes/admin_enrollments.rs
//! `/admin/enrollments` — "Enroll student in course" by enrollment number,
//! plus the organization's enrollment records. Organization owners/admins
//! only; the server re-validates every rule (published course, student of this
//! organization, no duplicates).

use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{
    use_toast_sender, Button, ButtonVariant, Card, Input, PageHeader, Select, SelectOption,
    ToastLevel,
};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

fn record_status_label(status: &str) -> &'static str {
    match status {
        "active" => "Enrolled",
        "removed" => "Removed",
        "pending_sign_up" => "Pending sign-up",
        _ => "Unknown",
    }
}

fn short_date(ts: &str) -> String {
    ts.get(..10).unwrap_or(ts).to_string()
}

/// The enroll form. `courses` are (id, title) of PUBLISHED courses only;
/// `on_submit` receives (course id, enrollment number).
#[component]
pub fn EnrollStudentForm(
    courses: Vec<(String, String)>,
    busy: bool,
    on_submit: EventHandler<(String, String)>,
) -> Element {
    let mut course = use_signal(String::new);
    let mut number = use_signal(String::new);
    if courses.is_empty() {
        return rsx! {
            div { class: "enroll-empty",
                p { "Publish a course first. Students can only be enrolled in published courses." }
                a { class: "ds-button ds-button--secondary", href: "/courses", "Open courses" }
            }
        };
    }
    let selected = {
        let current = course.read().clone();
        if courses.iter().any(|(id, _)| *id == current) {
            current
        } else {
            courses[0].0.clone()
        }
    };
    let options: Vec<SelectOption> = courses
        .iter()
        .map(|(id, title)| SelectOption {
            value: id.clone(),
            label: title.clone(),
        })
        .collect();
    let selected_for_submit = selected.clone();
    rsx! {
        form {
            class: "enroll-student-form",
            onsubmit: move |e: FormEvent| {
                e.prevent_default();
                let value = number.read().trim().to_string();
                if value.is_empty() {
                    return;
                }
                on_submit.call((selected_for_submit.clone(), value));
                number.set(String::new());
            },
            label { r#for: "enroll-course", "Course" }
            Select {
                id: "enroll-course".to_string(),
                value: selected,
                options,
                disabled: busy,
                on_change: move |v: String| course.set(v),
            }
            label { r#for: "enroll-number", "Enrollment number" }
            Input {
                id: "enroll-number".to_string(),
                value: number.read().clone(),
                input_type: "text".to_string(),
                placeholder: "e.g. RES-2026-001".to_string(),
                disabled: busy,
                on_input: move |v: String| number.set(v),
            }
            Button {
                label: if busy { "Enrolling…".to_string() } else { "Enroll student".to_string() },
                variant: ButtonVariant::Primary,
                button_type: "submit".to_string(),
                disabled: busy,
                on_click: move |_| {},
            }
        }
    }
}

/// Enrollment records: enrolled, removed, and pending-sign-up rows.
#[component]
pub fn EnrollmentRecordsTable(records: Vec<api::EnrollmentRecordDto>) -> Element {
    if records.is_empty() {
        return rsx! { p { class: "muted", "No enrollments yet." } };
    }
    let columns = vec![
        DataTableColumn::new("course", "Course"),
        DataTableColumn::new("student", "Student"),
        DataTableColumn::new("number", "Enrollment no."),
        DataTableColumn::new("status", "Status"),
        DataTableColumn::new("enrolled_at", "Enrolled"),
        DataTableColumn::new("enrolled_by", "Enrolled by"),
    ];
    let rows: Vec<DataTableRow> = records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let student = r
                .student_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .map(|name| format!("{name} ({})", r.student_email))
                .unwrap_or_else(|| r.student_email.clone());
            DataTableRow::new(
                format!("{}-{}-{i}", r.course_id, r.student_email),
                vec![
                    r.course_title.clone(),
                    student,
                    r.enrollment_number.clone().unwrap_or_else(|| "—".into()),
                    record_status_label(&r.status).to_string(),
                    short_date(&r.enrolled_at),
                    r.enrolled_by_name.clone().unwrap_or_else(|| "—".into()),
                ],
            )
        })
        .collect();
    rsx! {
        DataTable {
            columns,
            rows,
            caption: format!("{} enrollment records", records.len()),
        }
    }
}

#[component]
pub fn AdminEnrollments() -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();
    let mut toast = use_toast_sender();
    let mut filter = use_signal(String::new);
    let mut busy = use_signal(|| false);

    // Hooks run before any early return so their order never changes.
    let courses = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_courses(&api).await }
        }
    });
    let mut records = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            let course_filter = filter.read().clone();
            async move {
                let course = (!course_filter.is_empty()).then_some(course_filter.as_str());
                api::list_enrollment_records(&api, course).await
            }
        }
    });

    let user = match user_ctx.read().clone() {
        Some(u) => u,
        None => {
            nav.push(Route::Login {});
            return rsx! { p { "Redirecting…" } };
        }
    };
    if !user.can_manage_members() {
        return rsx! {
            div { class: "container",
                h1 { "Forbidden" }
                p { "Only organization administrators can enroll students." }
            }
        };
    }

    let all_courses: Vec<api::CourseDto> = courses
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let published: Vec<(String, String)> = all_courses
        .iter()
        .filter(|c| c.status == "published")
        .map(|c| (c.id.clone(), c.title.clone()))
        .collect();
    let mut filter_options = vec![SelectOption {
        value: String::new(),
        label: "All courses".to_string(),
    }];
    filter_options.extend(all_courses.iter().map(|c| SelectOption {
        value: c.id.clone(),
        label: c.title.clone(),
    }));

    let api_for_enroll = api.clone();
    let on_enroll = move |(course_id, number): (String, String)| {
        let api = api_for_enroll.clone();
        busy.set(true);
        spawn(async move {
            match api::enroll_by_number(&api, &course_id, &number).await {
                Ok(result) => {
                    let message = if result.state == "pending_sign_up" {
                        format!(
                            "Saved: {} will see {} after signing up.",
                            result.student_email, result.course_title
                        )
                    } else {
                        let who = result
                            .student_name
                            .clone()
                            .filter(|name| !name.trim().is_empty())
                            .unwrap_or_else(|| result.student_email.clone());
                        format!(
                            "Enrolled {who} ({}) in {}.",
                            result.enrollment_number, result.course_title
                        )
                    };
                    toast.push(ToastLevel::Success, "Student enrolled", message);
                    records.restart();
                }
                Err(err) => {
                    toast.push(
                        ToastLevel::Danger,
                        "Enrollment failed",
                        api::enrollment_error_message(&err),
                    );
                }
            }
            busy.set(false);
        });
    };

    let records_body = match records.read().as_ref() {
        Some(Ok(rows)) => rsx! { EnrollmentRecordsTable { records: rows.clone() } },
        Some(Err(err)) => rsx! { p { class: "error", "Could not load enrollment records: {err}" } },
        None => rsx! { p { class: "muted", "Loading enrollment records…" } },
    };

    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role,
        is_platform_admin: user.is_platform_admin,
    };
    let mut signout = crate::routes::use_signout_action();
    rsx! {
        AppShell {
            user: shell_user,
            on_signout: move |_| signout(),
            div { class: "admin-enrollments-page page-stack motion-page",
                PageHeader {
                    kicker: "Organization".to_string(),
                    title: "Enroll student in course".to_string(),
                    subtitle: "Pick a published course and enter the student's enrollment number. Invited students who have not signed up yet are enrolled as soon as they do.".to_string(),
                }
                Card {
                    EnrollStudentForm {
                        courses: published,
                        busy: *busy.read(),
                        on_submit: on_enroll,
                    }
                }
                Card {
                    div { class: "card-header",
                        h2 { "Enrollment records" }
                        Select {
                            value: filter.read().clone(),
                            options: filter_options,
                            on_change: move |v: String| filter.set(v),
                        }
                    }
                    {records_body}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(status: &str, name: Option<&str>) -> api::EnrollmentRecordDto {
        api::EnrollmentRecordDto {
            course_id: "c1".into(),
            course_title: "Algebra I".into(),
            course_status: "published".into(),
            student_user_id: name.map(|_| "u1".to_string()),
            student_name: name.map(str::to_string),
            student_email: "sam@example.com".into(),
            enrollment_number: Some("RES-001".into()),
            status: status.into(),
            enrolled_at: "2026-11-04T10:00:00Z".into(),
            enrolled_by_name: Some("Resonance Admin".into()),
            method: Some("enrollment_number".into()),
        }
    }

    #[test]
    fn admin_enrollments_form_renders_fields() {
        fn app() -> Element {
            rsx! {
                EnrollStudentForm {
                    courses: vec![("c1".to_string(), "Algebra I".to_string())],
                    busy: false,
                    on_submit: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Course"), "{html}");
        assert!(html.contains("Algebra I"), "{html}");
        assert!(html.contains("Enrollment number"), "{html}");
        assert!(html.contains("Enroll student"), "{html}");
    }

    #[test]
    fn form_without_published_courses_says_publish_first() {
        fn app() -> Element {
            rsx! {
                EnrollStudentForm { courses: Vec::new(), busy: false, on_submit: |_| {} }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Publish a course first"), "{html}");
    }

    #[test]
    fn enrollment_records_table_renders_rows() {
        let records = vec![
            record("active", Some("Sam Student")),
            record("pending_sign_up", None),
        ];
        fn app_inner(records: Vec<api::EnrollmentRecordDto>) -> Element {
            rsx! { EnrollmentRecordsTable { records } }
        }
        let mut vdom = VirtualDom::new_with_props(app_inner, records);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Sam Student"), "{html}");
        assert!(html.contains("RES-001"), "{html}");
        assert!(html.contains("Algebra I"), "{html}");
        assert!(html.contains("Enrolled"), "{html}");
        assert!(html.contains("Pending sign-up"), "{html}");
        assert!(html.contains("Resonance Admin"), "{html}");
    }
}
