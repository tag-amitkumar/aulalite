// crates/shell-web/src/routes/course_detail.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::course_detail::CourseDetail as CourseDetailView;

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

fn render_with_tab(slug: String, active_tab: &'static str) -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();

    let user = match user_ctx.read().clone() {
        Some(u) => u,
        None => { nav.push(Route::Login {}); return rsx! { p { "Redirecting…" } }; }
    };

    let course_resource = use_resource({
        let api = api.clone();
        let slug = slug.clone();
        move || {
            let api = api.clone();
            let slug = slug.clone();
            async move {
                let all = api::list_courses(&api).await?;
                all.into_iter().find(|c| c.slug == slug)
                    .ok_or(api::ApiError::Status(404, "course not found".into()))
            }
        }
    });

    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role.clone(),
        is_platform_admin: user.is_platform_admin,
    };

    let snap = course_resource.read_unchecked();
    let course_block: Element = match snap.as_ref() {
        Some(Ok(c)) => {
            let title = c.title.clone();
            let status = c.status.clone();
            let cover = c.cover_asset_id.clone();
            let can_admin = user.is_teacher();
            let slug_for_tab = slug.clone();
            rsx! {
                CourseDetailView {
                    course_title: title,
                    course_status: status,
                    course_cover_asset_id: cover,
                    can_admin: can_admin,
                    active_tab: active_tab.to_string(),
                    on_tab_change: move |tab: String| {
                        let slug = slug_for_tab.clone();
                        match tab.as_str() {
                            "outline" => { nav.push(Route::CourseDetail { slug }); }
                            "people" => { nav.push(Route::CoursePeople { slug }); }
                            "edit" => { nav.push(Route::CourseEdit { slug }); }
                            "schedule" => { nav.push(Route::CourseSchedule { slug }); }
                            "assignments" => { nav.push(Route::AssignmentList { slug }); }
                            _ => {}
                        };
                    },
                    div { "Tab content for {active_tab} — wired components land in subsequent route files." }
                }
            }
        }
        Some(Err(e)) => rsx! { p { class: "error", "Course not found: {e}" } },
        None => rsx! { p { "Loading…" } },
    };
    drop(snap);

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
            { course_block }
        }
    }
}

#[component]
pub fn CourseDetail(slug: String) -> Element { render_with_tab(slug, "outline") }

#[component]
pub fn CoursePeople(slug: String) -> Element { render_with_tab(slug, "people") }

#[component]
pub fn CourseEdit(slug: String) -> Element { render_with_tab(slug, "edit") }

#[component]
pub fn CourseSchedule(slug: String) -> Element { render_with_tab(slug, "schedule") }
