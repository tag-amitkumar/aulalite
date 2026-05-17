// crates/shell-web/src/routes/course_detail.rs
use core_types::TenantRole;
use design_system::{use_toast_sender, ToastLevel};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::active_session::{use_active_session_poll, PollState};
use features_courses::api;
use features_courses::api::{StartNowBody, StartNowOutcome};
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::course_builder::{CourseBuilder, LessonNode, ModuleNode};
use features_courses::course_detail::CourseDetail as CourseDetailView;
use features_courses::course_people::{
    ActiveCode, CoursePeople as CoursePeopleView, Member, PendingInvite,
};
use features_courses::live_now_banner::LiveNowBanner;
use features_courses::schedule_view::{ScheduleEntry, ScheduleView};
use features_courses::series_scheduler::{SeriesDraft, SeriesScheduler};
use features_courses::start_now_button::{StartNowButton, StartNowState};
use features_courses::start_now_modal::{StartNowDraft, StartNowModal};

use crate::contexts::UserContext;
use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

const DEFAULT_LESSON_TYPE: &str = "rich_text";

fn default_quick_session_title() -> String {
    let now = chrono::Utc::now();
    format!(
        "Quick session — {}",
        now.format("%b %-d, %Y %-I:%M %p UTC")
    )
}

fn can_admin_course(user: &UserContext, course: &api::CourseDto) -> bool {
    user.is_platform_admin
        || matches!(user.tenant_role, Some(TenantRole::OrgAdmin))
        || course.owner_user_id == user.user_id
}

fn derive_start_now_state(poll: &PollState, submitting: bool) -> StartNowState {
    if submitting {
        return StartNowState::Submitting;
    }
    match poll {
        PollState::Active(info) => StartNowState::Conflict {
            active_session_id: info.session_id.clone(),
        },
        _ => StartNowState::Idle,
    }
}

fn map_modules(modules: Vec<api::ModuleWithLessonsDto>) -> Vec<ModuleNode> {
    modules
        .into_iter()
        .map(|m| ModuleNode {
            id: m.id,
            title: m.title,
            lessons: m
                .lessons
                .into_iter()
                .map(|l| LessonNode {
                    id: l.id,
                    title: l.title,
                    r#type: l.r#type,
                })
                .collect(),
        })
        .collect()
}

fn map_members(members: Vec<api::CourseMemberDto>) -> Vec<Member> {
    members
        .into_iter()
        .map(|m| Member {
            user_id: m.user_id,
            display_name: m.display_name.unwrap_or_else(|| m.email.clone()),
            email: m.email,
            role: m.role,
            status: m.status,
        })
        .collect()
}

fn map_sessions(sessions: Vec<api::CourseSessionDto>, can_edit: bool) -> Vec<ScheduleEntry> {
    sessions
        .into_iter()
        .map(|s| ScheduleEntry {
            session_id: s.session_id,
            course_title: s.course_title,
            course_slug: s.course_slug,
            title: s.title,
            starts_at_display: s.starts_at,
            duration_minutes: s.duration_minutes,
            status: s.status,
            diverged: s.diverged,
            can_edit,
        })
        .collect()
}

fn map_invites(invites: Vec<api::CourseInvitationDto>) -> Vec<PendingInvite> {
    invites
        .into_iter()
        .filter(|i| i.status == "pending")
        .map(|i| PendingInvite {
            id: i.id,
            email: i.email,
            role: i.role,
            expires_at: i.expires_at,
        })
        .collect()
}

fn map_codes(codes: Vec<api::CodeSummaryDto>) -> Vec<ActiveCode> {
    codes
        .into_iter()
        .map(|c| ActiveCode {
            id: c.id,
            last4: c.last4,
            uses: c.uses,
            max_uses: c.max_uses,
        })
        .collect()
}

fn render_with_tab(slug: String, active_tab: &'static str) -> Element {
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

    let course_resource = use_resource({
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
            let can_admin = can_admin_course(&user, c);
            let course_id = c.id.clone();

            let course_id_for_now = course_id.clone();
            let slug_for_now = slug.clone();
            let poll_signal = use_active_session_poll(course_id.clone());
            let mut submitting = use_signal(|| false);
            let mut show_modal = use_signal(|| false);
            let mut toast = use_toast_sender();
            let api_clone = api.clone();

            let on_quick_start = {
                let api = api_clone.clone();
                let course_id = course_id_for_now.clone();
                let slug = slug_for_now.clone();
                let nav = nav;
                move |_: ()| {
                    let api = api.clone();
                    let course_id = course_id.clone();
                    let slug = slug.clone();
                    spawn(async move {
                        submitting.set(true);
                        let outcome = api::start_session_now(
                            &api,
                            &course_id,
                            &StartNowBody::default(),
                        )
                        .await;
                        match outcome {
                            StartNowOutcome::Created(dto) => {
                                nav.push(Route::LiveSession {
                                    slug: slug.clone(),
                                    session_id: dto.session_id,
                                });
                            }
                            StartNowOutcome::Conflict(conflict) => {
                                toast.push(
                                    ToastLevel::Warning,
                                    "Already live",
                                    "A session is already live in this course.",
                                );
                                nav.push(Route::LiveSession {
                                    slug: slug.clone(),
                                    session_id: conflict.active_session_id,
                                });
                            }
                            StartNowOutcome::Failed(e) => {
                                let (title_text, body_text) = match &e {
                                    api::ApiError::Status(403, _) => (
                                        "You no longer have permission",
                                        "Refresh the page and sign in again.".to_string(),
                                    ),
                                    _ => ("Couldn't start the session", format!("{e}")),
                                };
                                toast.push(ToastLevel::Danger, title_text, body_text);
                            }
                        }
                        submitting.set(false);
                    });
                }
            };

            let on_customize = move |_: ()| show_modal.set(true);

            let on_modal_cancel = move |_: ()| show_modal.set(false);

            let on_modal_submit = {
                let api = api_clone.clone();
                let course_id = course_id_for_now.clone();
                let slug = slug_for_now.clone();
                let nav = nav;
                move |d: StartNowDraft| {
                    let api = api.clone();
                    let course_id = course_id.clone();
                    let slug = slug.clone();
                    spawn(async move {
                        submitting.set(true);
                        let body = StartNowBody {
                            title: Some(d.title),
                            duration_minutes: Some(d.duration_minutes),
                            recording_enabled: Some(d.recording_enabled),
                        };
                        let outcome = api::start_session_now(&api, &course_id, &body).await;
                        match outcome {
                            StartNowOutcome::Created(dto) => {
                                show_modal.set(false);
                                nav.push(Route::LiveSession {
                                    slug,
                                    session_id: dto.session_id,
                                });
                            }
                            StartNowOutcome::Conflict(conflict) => {
                                show_modal.set(false);
                                toast.push(
                                    ToastLevel::Warning,
                                    "Already live",
                                    "A session is already live in this course.",
                                );
                                nav.push(Route::LiveSession {
                                    slug,
                                    session_id: conflict.active_session_id,
                                });
                            }
                            StartNowOutcome::Failed(e) => {
                                let (title_text, body_text) = match &e {
                                    api::ApiError::Status(403, _) => (
                                        "You no longer have permission",
                                        "Refresh the page and sign in again.".to_string(),
                                    ),
                                    _ => ("Couldn't start the session", format!("{e}")),
                                };
                                toast.push(ToastLevel::Danger, title_text, body_text);
                            }
                        }
                        submitting.set(false);
                    });
                }
            };

            let on_join_active = {
                let slug = slug_for_now.clone();
                let nav = nav;
                move |session_id: String| {
                    nav.push(Route::LiveSession {
                        slug: slug.clone(),
                        session_id,
                    });
                }
            };

            let poll_snapshot = poll_signal.read().clone();
            let start_state = derive_start_now_state(&poll_snapshot, *submitting.read());

            let extra_actions: Option<Element> = if can_admin {
                let modal_open = *show_modal.read();
                Some(rsx! {
                    StartNowButton {
                        state: start_state,
                        on_quick_start: on_quick_start,
                        on_customize: on_customize,
                        on_join_active: on_join_active.clone(),
                    }
                    if modal_open {
                        StartNowModal {
                            initial: StartNowDraft {
                                title: default_quick_session_title(),
                                duration_minutes: 60,
                                recording_enabled: true,
                            },
                            submitting: *submitting.read(),
                            on_submit: on_modal_submit,
                            on_cancel: on_modal_cancel,
                        }
                    }
                })
            } else {
                None
            };

            let banner: Option<Element> = if !can_admin {
                match &poll_snapshot {
                    PollState::Active(info) => {
                        let on_join = on_join_active.clone();
                        let active_id = info.session_id.clone();
                        let title = info.title.clone();
                        Some(rsx! {
                            LiveNowBanner {
                                title,
                                on_join: move |_| on_join(active_id.clone()),
                            }
                        })
                    }
                    _ => None,
                }
            } else {
                None
            };

            let slug_for_tab = slug.clone();
            let tab_body = match active_tab {
                "outline" => rsx! {
                    OutlineTab {
                        course_id: course_id.clone(),
                        can_edit: can_admin,
                    }
                },
                "people" if can_admin => rsx! {
                    PeopleTab {
                        course_id: course_id.clone(),
                    }
                },
                "people" => rsx! { p { "You do not have access to course people." } },
                "edit" if can_admin => rsx! {
                    CourseEditTab {
                        course: c.clone(),
                    }
                },
                "edit" => rsx! { p { "You do not have access to course settings." } },
                "schedule" => rsx! {
                    ScheduleTab {
                        course_id: course_id.clone(),
                        can_edit: can_admin,
                    }
                },
                _ => rsx! { p { "Unknown course tab." } },
            };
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
                            "people" if can_admin => { nav.push(Route::CoursePeople { slug }); }
                            "edit" if can_admin => { nav.push(Route::CourseEdit { slug }); }
                            "schedule" => { nav.push(Route::CourseSchedule { slug }); }
                            "assignments" => { nav.push(Route::AssignmentList { slug }); }
                            _ => {}
                        };
                    },
                    extra_actions: extra_actions,
                    banner: banner,
                    { tab_body }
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
fn CourseEditTab(course: api::CourseDto) -> Element {
    let api = use_api();
    let mut title = use_signal(|| course.title.clone());
    let mut description = use_signal(|| course.description.clone().unwrap_or_default());
    let mut status = use_signal(|| course.status.clone());
    let mut saving = use_signal(|| false);
    let mut error: Signal<Option<String>> = use_signal(|| None);
    let mut saved = use_signal(|| false);
    let mut toast = use_toast_sender();
    let course_id = course.id.clone();

    let on_submit = move |event: FormEvent| {
        event.prevent_default();

        let api = api.clone();
        let course_id = course_id.clone();
        spawn(async move {
            saving.set(true);
            error.set(None);
            saved.set(false);

            let title_value = title.read().clone();
            let description_value = description.read().clone();
            let status_value = status.read().clone();
            let body = api::PatchCourseBody {
                title: Some(title_value.as_str()),
                description: Some(description_value.as_str()),
                status: Some(status_value.as_str()),
                cover_asset_id: None,
            };

            match api::patch_course(&api, &course_id, &body).await {
                Ok(_) => {
                    saved.set(true);
                    toast.push(ToastLevel::Success, "Saved", "Course settings updated.");
                }
                Err(e) => {
                    let msg = format!("{e}");
                    toast.push(ToastLevel::Danger, "Save failed", msg.clone());
                    error.set(Some(msg));
                }
            }

            saving.set(false);
        });
    };

    rsx! {
        form { class: "course-edit-tab", onsubmit: on_submit,
            h2 { "Course settings" }
            label { "Title" }
            input {
                value: "{title}",
                oninput: move |e| title.set(e.value()),
            }

            label { "Description" }
            textarea {
                rows: 5,
                value: "{description}",
                oninput: move |e| description.set(e.value()),
            }

            label { "Status" }
            select {
                value: "{status}",
                onchange: move |e| status.set(e.value()),
                option { value: "draft", "Draft" }
                option { value: "published", "Published" }
                option { value: "archived", "Archived" }
            }

            if let Some(err) = error.read().as_ref() {
                p { class: "error", "{err}" }
            }
            if *saved.read() {
                p { class: "muted", "Course settings saved." }
            }
            button {
                r#type: "submit",
                disabled: *saving.read(),
                if *saving.read() { "Saving..." } else { "Save course" }
            }
        }
    }
}

#[component]
fn OutlineTab(course_id: String, can_edit: bool) -> Element {
    let api = use_api();
    let outline = use_resource({
        let api = api.clone();
        let course_id = course_id.clone();
        move || {
            let api = api.clone();
            let course_id = course_id.clone();
            async move { api::get_course_outline(&api, &course_id).await }
        }
    });

    let snap = outline.read_unchecked();
    let content = match snap.as_ref() {
        Some(Ok(modules)) => {
            let modules = map_modules(modules.clone());
            if can_edit {
                rsx! {
                    CourseBuilder {
                        modules,
                        on_add_module: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |_| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::CreateModuleBody { title: "Untitled module" };
                                    if api::create_module(&api, &course_id, &body).await.is_ok() {
                                        outline.restart();
                                    }
                                });
                            }
                        },
                        on_add_lesson: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |module_id: String| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::CreateLessonBody {
                                        r#type: DEFAULT_LESSON_TYPE,
                                        title: "Untitled lesson",
                                        body_md: None,
                                        live_session_id: None,
                                    };
                                    if api::create_lesson(&api, &course_id, &module_id, &body).await.is_ok() {
                                        outline.restart();
                                    }
                                });
                            }
                        },
                        on_lesson_clicked: move |_| {},
                        on_modules_reordered: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |module_ids: Vec<String>| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::ReorderModulesBody { module_ids };
                                    if api::reorder_modules(&api, &course_id, &body).await.is_ok() {
                                        outline.restart();
                                    }
                                });
                            }
                        },
                        on_lessons_reordered: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |(module_id, lesson_ids): (String, Vec<String>)| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::ReorderLessonsBody { lesson_ids };
                                    if api::reorder_lessons(&api, &course_id, &module_id, &body).await.is_ok() {
                                        outline.restart();
                                    }
                                });
                            }
                        },
                        on_module_renamed: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |(module_id, new_title): (String, String)| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::PatchModuleBody {
                                        title: Some(new_title.as_str()),
                                    };
                                    match api::patch_module(&api, &course_id, &module_id, &body)
                                        .await
                                    {
                                        Ok(_) => outline.restart(),
                                        Err(e) => tracing::warn!("rename module failed: {e}"),
                                    }
                                });
                            }
                        },
                        on_lesson_renamed: {
                            let api = api.clone();
                            let course_id = course_id.clone();
                            move |(module_id, lesson_id, new_title): (String, String, String)| {
                                let api = api.clone();
                                let course_id = course_id.clone();
                                let mut outline = outline;
                                spawn(async move {
                                    let body = api::PatchLessonBody {
                                        title: Some(new_title.as_str()),
                                    };
                                    match api::patch_lesson(&api, &course_id, &module_id, &lesson_id, &body)
                                        .await
                                    {
                                        Ok(_) => outline.restart(),
                                        Err(e) => tracing::warn!("rename lesson failed: {e}"),
                                    }
                                });
                            }
                        },
                    }
                }
            } else {
                rsx! {
                    ReadOnlyOutline {
                        modules,
                    }
                }
            }
        }
        Some(Err(e)) => rsx! { p { class: "error", "Could not load course outline: {e}" } },
        None => rsx! { p { "Loading outline…" } },
    };
    drop(snap);

    content
}

#[component]
fn ReadOnlyOutline(modules: Vec<ModuleNode>) -> Element {
    if modules.is_empty() {
        return rsx! {
            div { class: "course-outline-readonly empty",
                h2 { "No modules yet" }
                p { "Course outline content will appear here when modules are published." }
            }
        };
    }

    rsx! {
        div { class: "course-outline-readonly",
            ol { class: "outline-modules",
                for module in &modules {
                    li { key: "{module.id}", class: "outline-module",
                        h3 { "{module.title}" }
                        if module.lessons.is_empty() {
                            p { class: "muted", "No lessons yet." }
                        } else {
                            ol { class: "outline-lessons",
                                for lesson in &module.lessons {
                                    li { key: "{lesson.id}", class: "outline-lesson",
                                        span { class: "type-pill", "{lesson.r#type}" }
                                        span { class: "lesson-title", "{lesson.title}" }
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

#[component]
fn PeopleTab(course_id: String) -> Element {
    let api = use_api();
    let members = use_resource({
        let api = api.clone();
        let course_id = course_id.clone();
        move || {
            let api = api.clone();
            let course_id = course_id.clone();
            async move { api::list_course_members(&api, &course_id).await }
        }
    });
    let invites = use_resource({
        let api = api.clone();
        let course_id = course_id.clone();
        move || {
            let api = api.clone();
            let course_id = course_id.clone();
            async move { api::list_course_invitations(&api, &course_id).await }
        }
    });
    let codes = use_resource({
        let api = api.clone();
        let course_id = course_id.clone();
        move || {
            let api = api.clone();
            let course_id = course_id.clone();
            async move { api::list_enrollment_codes(&api, &course_id).await }
        }
    });

    let members_snap = members.read_unchecked();
    let invites_snap = invites.read_unchecked();
    let codes_snap = codes.read_unchecked();

    let content = match (
        members_snap.as_ref(),
        invites_snap.as_ref(),
        codes_snap.as_ref(),
    ) {
        (Some(Ok(members)), Some(Ok(invites_data)), Some(Ok(codes_data))) => rsx! {
            CoursePeopleView {
                members: map_members(members.clone()),
                pending_invites: map_invites(invites_data.clone()),
                active_codes: map_codes(codes_data.clone()),
                on_invite_clicked: move |_| {},
                on_code_clicked: move |_| {},
                on_revoke_invite: {
                    let api = api.clone();
                    let course_id = course_id.clone();
                    move |invitation_id: String| {
                        let api = api.clone();
                        let course_id = course_id.clone();
                        let mut invites = invites;
                        spawn(async move {
                            if api::revoke_course_invitation(&api, &course_id, &invitation_id).await.is_ok() {
                                invites.restart();
                            }
                        });
                    }
                },
                on_revoke_code: {
                    let api = api.clone();
                    let course_id = course_id.clone();
                    move |code_id: String| {
                        let api = api.clone();
                        let course_id = course_id.clone();
                        let mut codes = codes;
                        spawn(async move {
                            if api::revoke_enrollment_code(&api, &course_id, &code_id).await.is_ok() {
                                codes.restart();
                            }
                        });
                    }
                },
            }
        },
        (Some(Err(e)), _, _) => rsx! { p { class: "error", "Could not load members: {e}" } },
        (_, Some(Err(e)), _) => rsx! { p { class: "error", "Could not load invitations: {e}" } },
        (_, _, Some(Err(e))) => {
            rsx! { p { class: "error", "Could not load enrollment codes: {e}" } }
        }
        _ => rsx! { p { "Loading people…" } },
    };

    drop(codes_snap);
    drop(invites_snap);
    drop(members_snap);

    content
}

#[component]
fn ScheduleTab(course_id: String, can_edit: bool) -> Element {
    let api = use_api();
    let sessions = use_resource({
        let api = api.clone();
        let course_id = course_id.clone();
        move || {
            let api = api.clone();
            let course_id = course_id.clone();
            async move { api::list_course_sessions(&api, &course_id).await }
        }
    });

    let snap = sessions.read_unchecked();
    let schedule = match snap.as_ref() {
        Some(Ok(sessions)) => rsx! {
            ScheduleView {
                entries: map_sessions(sessions.clone(), can_edit),
                on_cancel: move |_| {},
                on_reschedule: move |_| {},
            }
        },
        Some(Err(e)) => rsx! { p { class: "error", "Could not load schedule: {e}" } },
        None => rsx! { p { "Loading schedule…" } },
    };
    drop(snap);

    rsx! {
        div { class: "course-schedule-tab",
            if can_edit {
                SeriesScheduler {
                    initial: SeriesDraft {
                        title: String::new(),
                        starts_at_iso: String::new(),
                        duration_minutes: 60,
                        frequency: "none".to_string(),
                        byweekday: Vec::new(),
                        end_kind: "count".to_string(),
                        occurrence_count: Some(1),
                        end_until_iso: None,
                        recording_enabled: Some(true),
                    },
                    preview: Vec::<String>::new(),
                    on_change: move |_| {},
                    on_submit: move |_| {},
                    submitting: false,
                    error: None,
                }
            }
            { schedule }
        }
    }
}

#[component]
pub fn CourseDetail(slug: String) -> Element {
    render_with_tab(slug, "outline")
}

#[component]
pub fn CoursePeople(slug: String) -> Element {
    render_with_tab(slug, "people")
}

#[component]
pub fn CourseEdit(slug: String) -> Element {
    render_with_tab(slug, "edit")
}

#[component]
pub fn CourseSchedule(slug: String) -> Element {
    render_with_tab(slug, "schedule")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn course(owner_user_id: &str) -> api::CourseDto {
        api::CourseDto {
            id: "course-1".to_string(),
            slug: "math".to_string(),
            title: "Math".to_string(),
            description: None,
            status: "draft".to_string(),
            cover_asset_id: None,
            owner_user_id: owner_user_id.to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn user(
        user_id: &str,
        tenant_role: Option<TenantRole>,
        is_platform_admin: bool,
    ) -> UserContext {
        UserContext {
            user_id: user_id.to_string(),
            display_name: "Test User".to_string(),
            email: "test@example.test".to_string(),
            tenant_role,
            is_platform_admin,
        }
    }

    #[component]
    fn CourseEditTabHarness(course: api::CourseDto) -> Element {
        use design_system::ToastQueue;

        let api_signal = use_signal(|| api::ApiContext {
            base_url: "http://localhost:8080".to_string(),
            id_token: String::new(),
        });
        use_context_provider::<Signal<api::ApiContext>>(|| api_signal);
        use_context_provider::<Signal<ToastQueue>>(|| Signal::new(ToastQueue::new()));

        rsx! {
            CourseEditTab {
                course,
            }
        }
    }

    #[test]
    fn tenant_teacher_without_ownership_is_not_course_admin() {
        let user = user("teacher-1", Some(TenantRole::Teacher), false);
        assert!(!can_admin_course(&user, &course("teacher-2")));
    }

    #[test]
    fn owner_org_admin_and_platform_admin_are_course_admins() {
        assert!(can_admin_course(
            &user("owner-1", Some(TenantRole::Student), false),
            &course("owner-1")
        ));
        assert!(can_admin_course(
            &user("admin-1", Some(TenantRole::OrgAdmin), false),
            &course("owner-1")
        ));
        assert!(can_admin_course(
            &user("platform-1", Some(TenantRole::Student), true),
            &course("owner-1")
        ));
    }

    #[test]
    fn default_lesson_type_matches_backend_contract() {
        assert_eq!(DEFAULT_LESSON_TYPE, "rich_text");
    }

    #[test]
    fn course_edit_tab_renders_existing_course_values() {
        let mut dom = VirtualDom::new_with_props(
            CourseEditTabHarness,
            CourseEditTabHarnessProps {
                course: api::CourseDto {
                    description: Some("Introductory algebra".to_string()),
                    status: "published".to_string(),
                    ..course("owner-1")
                },
            },
        );
        let _ = dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);

        assert!(
            html.contains("Course settings"),
            "html missing heading: {html}"
        );
        assert!(html.contains("Math"), "html missing title: {html}");
        assert!(
            html.contains("Introductory algebra"),
            "html missing description: {html}"
        );
        assert!(
            html.contains("<select"),
            "html missing status select: {html}"
        );
        assert!(
            html.contains(r#"option value="draft""#),
            "html missing draft status option: {html}"
        );
        assert!(
            html.contains(r#"option value="published""#),
            "html missing published status option: {html}"
        );
        assert!(
            html.contains(r#"option value="archived""#),
            "html missing archived status option: {html}"
        );
    }

    #[test]
    fn read_only_outline_omits_builder_edit_controls() {
        let modules = vec![ModuleNode {
            id: "module-1".to_string(),
            title: "Week 1".to_string(),
            lessons: vec![LessonNode {
                id: "lesson-1".to_string(),
                title: "Limits".to_string(),
                r#type: "rich_text".to_string(),
            }],
        }];
        let mut dom = VirtualDom::new_with_props(ReadOnlyOutline, ReadOnlyOutlineProps { modules });
        let _ = dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);

        assert!(html.contains("Week 1"), "html missing module: {html}");
        assert!(html.contains("Limits"), "html missing lesson: {html}");
        assert!(
            !html.contains("+ Add lesson"),
            "html has edit control: {html}"
        );
        assert!(!html.contains("+ Module"), "html has edit control: {html}");
    }

    #[test]
    fn course_detail_header_shows_edit_affordance_for_admin() {
        fn app() -> Element {
            rsx! {
                features_courses::course_detail::CourseDetail {
                    course_title: "Math".to_string(),
                    course_status: "draft".to_string(),
                    course_cover_asset_id: None::<String>,
                    can_admin: true,
                    active_tab: "outline".to_string(),
                    on_tab_change: move |_: String| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        let _ = vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-page-header-actions"),
            "expected page-header actions slot for admin: {html}"
        );
        assert!(
            html.contains(">Edit</button>"),
            "expected admin Edit button: {html}"
        );
    }

    #[test]
    fn course_detail_header_hides_edit_affordance_for_non_admin() {
        fn app() -> Element {
            rsx! {
                features_courses::course_detail::CourseDetail {
                    course_title: "Math".to_string(),
                    course_status: "draft".to_string(),
                    course_cover_asset_id: None::<String>,
                    can_admin: false,
                    active_tab: "outline".to_string(),
                    on_tab_change: move |_: String| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        let _ = vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains(">Edit</button>"),
            "non-admin should not see edit button: {html}"
        );
    }
}
