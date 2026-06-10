// crates/shell-web/src/routes/dashboard.rs
use core_types::TenantRole;
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::dashboard::{Dashboard as DashboardView, EnrolledCourse};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

#[component]
pub fn Dashboard() -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();

    if user_ctx.read().is_none() {
        nav.push(Route::Login {});
        return rsx! { p { "Redirecting…" } };
    }

    let courses_resource = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_my_courses(&api).await }
        }
    });
    let schedule_resource = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_my_schedule(&api).await }
        }
    });
    // Lesson progress for the resume strip. Best-effort: a failure (e.g. a
    // teacher with no student enrollments) just hides the strip.
    let progress_resource = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::get_my_progress(&api).await }
        }
    });

    let user = match user_ctx.read().as_ref() {
        Some(u) => ShellUser {
            display_name: u.display_name.clone(),
            email: u.email.clone(),
            tenant_role: u.tenant_role.clone(),
            is_platform_admin: u.is_platform_admin,
        },
        None => return rsx! { p { "Loading…" } },
    };

    let display_name = user.display_name.clone();

    // Tri-state for both resources: loading | error | data. Errors must be
    // user-visible — silently rendering an empty dashboard would mask
    // outages.
    let courses_state: Result<Vec<EnrolledCourse>, Option<String>> = {
        let snap = courses_resource.read_unchecked();
        match snap.as_ref() {
            Some(Ok(cs)) => Ok(cs
                .iter()
                .map(|c| EnrolledCourse {
                    course_id: c.course_id.clone(),
                    slug: c.slug.clone(),
                    title: c.title.clone(),
                    status: c.status.clone(),
                    role: c.role.clone(),
                    next_session_at: c.next_session_at.clone(),
                })
                .collect()),
            Some(Err(e)) => Err(Some(format!("{e}"))),
            None => Err(None),
        }
    };
    let schedule_state: Result<usize, Option<String>> = {
        let snap = schedule_resource.read_unchecked();
        match snap.as_ref() {
            Some(Ok(s)) => Ok(s.len()),
            Some(Err(e)) => Err(Some(format!("{e}"))),
            None => Err(None),
        }
    };

    // Org-admins (and platform admins) with zero courses see the onboarding CTA
    // banner. It naturally disappears once a course exists — no backend
    // "onboarded" flag needed.
    let is_admin =
        user.is_platform_admin || matches!(user.tenant_role, Some(TenantRole::OrgAdmin));

    let my_progress: Vec<api::MyCourseProgressDto> = {
        let snap = progress_resource.read_unchecked();
        match snap.as_ref() {
            Some(Ok(p)) => p.clone(),
            _ => Vec::new(),
        }
    };
    let resume_strip: Element = rsx! {
        features_courses::gamify_panel::GamifyStrip {}
        features_courses::course_progress::ResumeLearningStrip {
            progress: my_progress,
            on_resume: move |(slug, lesson_id): (String, String)| {
                nav.push(Route::LessonPage { slug, lesson_id });
            },
        }
    };

    let dashboard_body: Element = match (&courses_state, &schedule_state) {
        (Ok(enrolled), Ok(upcoming_count)) => rsx! {
            {resume_strip}
            DashboardView {
                display_name: display_name.clone(),
                courses: enrolled.clone(),
                upcoming_count: *upcoming_count,
                show_setup_banner: is_admin && enrolled.is_empty(),
            }
        },
        (Err(Some(e)), _) => rsx! { p { class: "error",
            "Could not load your courses: {e}"
        } },
        (_, Err(Some(e))) => rsx! { p { class: "error",
            "Could not load your schedule: {e}"
        } },
        _ => rsx! { p { "Loading dashboard…" } },
    };

    rsx! {
        AppShell {
            user: user,
            on_signout: move |_| {
                #[cfg(target_arch = "wasm32")]
                {
                    use platform_bridge::PlatformBridge;
                    spawn(async move {
                        let _ = platform_bridge::web::WebBridge.sign_out().await;
                    });
                }
                nav.push(Route::Login {});
            },
            { dashboard_body }
        }
    }
}
