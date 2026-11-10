// crates/shell-web/src/routes/course_new.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::{self, CreateCourseBody};
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::course_create::{CourseCreate, CourseCreateInput};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

#[component]
pub fn CourseNew() -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();
    // Read before any early return so the hook order never changes.
    let is_org_admin = user_ctx
        .read()
        .as_ref()
        .is_some_and(|u| u.can_manage_organization());
    let subjects_res = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_subjects(&api).await }
        }
    });
    let teachers_res = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move {
                if is_org_admin {
                    api::list_tenant_memberships(&api)
                        .await
                        .map(|list| list.memberships)
                } else {
                    Ok(Vec::new())
                }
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
    if !user.can_teach() {
        nav.replace(Route::CourseList {});
        return rsx! { p { "This workspace role cannot create courses. Redirecting…" } };
    }

    let subjects: Vec<(String, String)> = subjects_res
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|list| {
            list.iter()
                .map(|s| (s.id.clone(), s.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let teachers: Vec<(String, String)> = teachers_res
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|members| {
            members
                .iter()
                .filter(|m| m.role == "teacher" && m.status == "active")
                .map(|m| {
                    let label = m
                        .display_name
                        .clone()
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| m.email.clone())
                        .unwrap_or_else(|| m.user_id.clone());
                    (m.user_id.clone(), label)
                })
                .collect()
        })
        .unwrap_or_default();

    let create_fn =
        move |(input, cb): (CourseCreateInput, EventHandler<Result<String, String>>)| {
            let api = api.clone();
            spawn(async move {
                // A subject typed as "New subject…" is created (or reused) first.
                let subject_id = match input.new_subject.as_deref() {
                    Some(name) => match api::create_subject(&api, name).await {
                        Ok(subject) => Some(subject.id),
                        Err(e) => {
                            cb.call(Err(format!("{e}")));
                            return;
                        }
                    },
                    None => input.subject_id.clone(),
                };
                let body = CreateCourseBody {
                    title: &input.title,
                    description: if input.description.is_empty() {
                        None
                    } else {
                        Some(&input.description)
                    },
                    subject_id: subject_id.as_deref(),
                    teacher_user_id: input.teacher_user_id.as_deref(),
                    status: Some(if input.publish { "published" } else { "draft" }),
                };
                match api::create_course(&api, &body).await {
                    Ok(c) => cb.call(Ok(c.slug)),
                    Err(e) => cb.call(Err(format!("{e}"))),
                }
            });
        };

    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role,
        is_platform_admin: user.is_platform_admin,
    };

    rsx! {
        AppShell {
            user: shell_user,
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
            CourseCreate {
                on_created: move |slug: String| { nav.push(Route::CourseDetail { slug }); },
                create_fn: create_fn,
                subjects: subjects,
                teachers: teachers,
                show_teacher_picker: is_org_admin,
            }
        }
    }
}
