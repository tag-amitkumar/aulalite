// crates/shell-web/src/routes/recordings_list.rs
//
// Course-level recordings list. Each row links to the live session's replay
// view. Renders Loading | Error | Empty | Loaded states (matches the
// project-wide four-state pattern).
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

#[component]
pub fn CourseRecordings(slug: String) -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();

    let user = match user_ctx.read().clone() {
        Some(u) => u,
        None => {
            nav.push(Route::Login {});
            return rsx! { p { "Redirecting…" } };
        }
    };

    // Resolve slug → course id, then fetch recordings.
    let course = use_resource({
        let api = api.clone();
        let slug = slug.clone();
        move || {
            let api = api.clone();
            let slug = slug.clone();
            async move {
                let all = api::list_courses(&api).await?;
                all.into_iter()
                    .find(|c| c.slug == slug)
                    .ok_or(api::ApiError::Status(404, "course not found".into()))
            }
        }
    });
    let recordings = use_resource({
        let api = api.clone();
        let course = course;
        move || {
            let api = api.clone();
            async move {
                let snap = course.read_unchecked();
                let cid = snap
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .map(|c| c.id.clone());
                drop(snap);
                match cid {
                    Some(cid) => api::list_course_recordings(&api, &cid).await,
                    None => Ok(Vec::new()),
                }
            }
        }
    });

    let course_snap = course.read_unchecked();
    let recs_snap = recordings.read_unchecked();

    let body: Element = match (course_snap.as_ref(), recs_snap.as_ref()) {
        (Some(Ok(c)), Some(Ok(rows))) => {
            let course_slug = c.slug.clone();
            let course_title = c.title.clone();
            if rows.is_empty() {
                rsx! {
                    div { class: "course-recordings-page motion-page",
                        h1 { "Recordings — {course_title}" }
                        p { class: "muted",
                            "No recordings yet. Recordings appear after live classes end and finish processing."
                        }
                    }
                }
            } else {
                let rows = rows.clone();
                rsx! {
                    div { class: "course-recordings-page motion-page",
                        h1 { "Recordings — {course_title}" }
                        ul { class: "recordings-list",
                            for r in rows.iter() {
                                {
                                    let session_id = r.session_id.clone();
                                    let title = r.session_title.clone();
                                    let starts_at = r.starts_at.clone();
                                    let status = r.processing_status.clone();
                                    let mins = r.duration_seconds / 60;
                                    let secs = r.duration_seconds % 60;
                                    let course_slug = course_slug.clone();
                                    let is_available = r.has_playback && status == "available";
                                    rsx! {
                                        li { key: "{r.recording_id}", class: "recording-item",
                                            div { class: "row-1",
                                                span { class: "title", "{title}" }
                                                span { class: "muted", "{starts_at}" }
                                            }
                                            div { class: "row-2",
                                                span { "{mins}:{secs:02} · status: {status}" }
                                                if is_available {
                                                    a {
                                                        href: "/courses/{course_slug}/sessions/{session_id}",
                                                        "Watch replay"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (Some(Err(e)), _) => rsx! { p { class: "error", "Could not load course: {e}" } },
        (_, Some(Err(e))) => rsx! { p { class: "error", "Could not load recordings: {e}" } },
        _ => rsx! { p { "Loading recordings…" } },
    };
    drop(course_snap);
    drop(recs_snap);

    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role.clone(),
        is_platform_admin: user.is_platform_admin,
    };

    rsx! {
        AppShell {
            user: shell_user,
            on_signout: move |_| {
                #[cfg(target_arch = "wasm32")]
                {
                    use platform_bridge::PlatformBridge;
                    spawn(async move { let _ = platform_bridge::web::WebBridge.sign_out().await; });
                }
                nav.push(Route::Login {});
            },
            { body }
        }
    }
}
