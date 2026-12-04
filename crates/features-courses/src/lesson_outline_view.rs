// crates/features-courses/src/lesson_outline_view.rs
//! Student-side display: type-switches a single lesson into rich_text /
//! video / live_session / file_bundle render branches.

use crate::api::{self, fetch_json, ApiContext};
use crate::file_asset_image::FileAssetImage;
use design_system::{Card, FileCard};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct LessonView {
    pub id: String,
    pub r#type: String, // 'rich_text' | 'video' | 'live_session' | 'file_bundle'
    pub title: String,
    pub body_md: Option<String>,
    pub video_asset_id: Option<String>,
    pub live_session_id: Option<String>,
}

#[derive(serde::Deserialize, Clone)]
struct LessonFile {
    asset_id: String,
    filename: String,
    content_type: String,
    size_bytes: i64,
}

#[derive(serde::Deserialize)]
struct UrlResponse {
    url: String,
}

/// Optional drip/prerequisite lock reason. When `Some`, the lesson body is
/// replaced by a locked notice. Callers compute this from
/// `GET /v1/courses/:cid/lessons/lock-state` (see `course_progress.rs`) and
/// pass it in — kept as a prop (not self-fetched) so this component does not
/// add conditional hooks that could violate Dioxus's rules of hooks.
#[derive(Props, Clone, PartialEq)]
pub struct LessonOutlineViewProps {
    pub lesson: LessonView,
    /// Course slug for building the join-session link
    /// (`/courses/{slug}/sessions/{id}`). Optional so older call sites keep
    /// compiling; without it the live-session CTA renders without a link.
    #[props(default)]
    pub course_slug: Option<String>,
    /// When set, the lesson is locked for the caller and the body is replaced
    /// by a notice carrying this reason (drip date / unmet prerequisites).
    #[props(default)]
    pub locked_reason: Option<String>,
}

#[component]
pub fn LessonOutlineView(props: LessonOutlineViewProps) -> Element {
    let lesson = props.lesson.clone();

    if let Some(reason) = props.locked_reason.clone() {
        return rsx! {
            Card {
                h3 { "{lesson.title}" }
                div { class: "lesson-locked-notice",
                    span { class: "lesson-locked-notice-icon", "🔒" }
                    div {
                        p { class: "lesson-locked-notice-title", "This lesson is locked" }
                        p { class: "lesson-locked-notice-reason", "{reason}" }
                    }
                }
            }
        };
    }

    rsx! {
        Card {
            h3 { "{lesson.title}" }
            match lesson.r#type.as_str() {
                "rich_text" => rsx! {
                    {render_markdown(lesson.body_md.as_deref().unwrap_or(""))}
                },
                "video" => rsx! {
                    {render_video(&lesson)}
                },
                "live_session" => rsx! {
                    {render_live_session(&lesson, props.course_slug.as_deref())}
                },
                "file_bundle" => rsx! {
                    LessonFileBundleBody { key: "{lesson.id}", lesson_id: lesson.id.clone() }
                },
                _ => rsx! { p { "Unknown lesson type." } },
            }
        }
    }
}

/// Live-session branch: a designed join block instead of a raw status word.
/// With a `course_slug` the CTA is a prominent link-button to the live room;
/// without one (older call sites) the styled block renders link-less.
fn render_live_session(lesson: &LessonView, course_slug: Option<&str>) -> Element {
    let Some(sid) = lesson.live_session_id.as_deref() else {
        return rsx! {
            p { class: "live-session-pointer muted", "Live session not yet scheduled." }
        };
    };
    let href = course_slug.map(|slug| format!("/courses/{slug}/sessions/{sid}"));
    rsx! {
        div { class: "live-session-cta",
            div { class: "live-session-cta-copy",
                span { class: "live-session-cta-title", "This lesson meets live" }
                p { class: "live-session-cta-sub",
                    "Head to the live classroom to take part — video, chat, and the whiteboard are all in the room."
                }
            }
            if let Some(href) = href {
                a { class: "ds-button ds-button--primary live-session-cta-join", href: "{href}",
                    "Join live session"
                }
            }
        }
    }
}

fn render_markdown(body: &str) -> Element {
    let out = crate::markdown::render_user_markdown_html(body);
    rsx! {
        div { class: "lesson-md", dangerous_inner_html: "{out}" }
    }
}

/// Video branch. Hook-free: it only picks the child component, which owns the
/// presigned-URL resource in its own scope.
fn render_video(lesson: &LessonView) -> Element {
    match lesson.video_asset_id.as_ref() {
        Some(asset_id) => rsx! {
            LessonVideoBody { key: "{lesson.id}", asset_id: asset_id.clone() }
        },
        None => rsx! { p { class: "muted", "No video uploaded yet." } },
    }
}

/// Own scope so its hooks are unconditional (the parent renders a different
/// branch per lesson type, and Dioxus reuses the parent scope across lesson
/// navigation). The resource is reactive on `asset_id` so swapping lessons
/// refetches instead of showing the previous lesson's video.
#[component]
fn LessonVideoBody(asset_id: String) -> Element {
    let cx = api::use_api();
    let url_resource = use_resource(use_reactive!(|asset_id| {
        let cx = cx.clone();
        async move {
            let path = format!("/v1/file-assets/{asset_id}/url");
            fetch_json::<UrlResponse>(&cx, "GET", &path, None::<&()>)
                .await
                .map(|r| r.url)
        }
    }));

    match &*url_resource.read_unchecked() {
        Some(Ok(url)) => rsx! {
            video { controls: true, src: "{url}", class: "lesson-video" }
        },
        Some(Err(_)) => rsx! { p { class: "form-error", "Video unavailable." } },
        None => rsx! { p { "Loading video…" } },
    }
}

/// Own scope (see `LessonVideoBody`), reactive on `lesson_id`.
#[component]
fn LessonFileBundleBody(lesson_id: String) -> Element {
    let cx = api::use_api();
    let resource_cx = cx.clone();
    let files = use_resource(use_reactive!(|lesson_id| {
        let cx = resource_cx.clone();
        async move {
            let path = format!("/v1/lessons/{lesson_id}/files");
            fetch_json::<Vec<LessonFile>>(&cx, "GET", &path, None::<&()>).await
        }
    }));

    match &*files.read_unchecked() {
        Some(Ok(list)) if list.is_empty() => rsx! {
            p { class: "muted", "No files attached." }
        },
        Some(Ok(list)) => {
            let list_clone = list.clone();
            rsx! {
                ul { class: "lesson-file-list",
                    for f in list_clone {
                        li { key: "{f.asset_id}",
                            LessonFileRow {
                                api: cx.clone(),
                                asset_id: f.asset_id.clone(),
                                filename: f.filename.clone(),
                                content_type: f.content_type.clone(),
                                size_bytes: f.size_bytes,
                            }
                        }
                    }
                }
            }
        }
        Some(Err(_)) => rsx! { p { class: "form-error", "Couldn't load files." } },
        None => rsx! { p { "Loading files…" } },
    }
}

#[derive(Props, Clone, PartialEq)]
struct LessonFileRowProps {
    /// Passed in rather than resolved with `use_api()` per row: a hook inside a
    /// `for` body runs a variable number of times per render.
    api: ApiContext,
    asset_id: String,
    filename: String,
    content_type: String,
    size_bytes: i64,
}

#[component]
fn LessonFileRow(props: LessonFileRowProps) -> Element {
    let cx_open = props.api.clone();
    let open_asset_id = props.asset_id.clone();
    rsx! {
        FileCard {
            filename: props.filename.clone(),
            size_bytes: props.size_bytes,
            content_type: props.content_type.clone(),
            on_open: move |_| {
                #[cfg(target_arch = "wasm32")]
                {
                    let cx = cx_open.clone();
                    let asset_id = open_asset_id.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        let path = format!("/v1/file-assets/{asset_id}/url");
                        if let Ok(r) = fetch_json::<UrlResponse>(
                            &cx, "GET", &path, None::<&()>
                        ).await {
                            if let Some(win) = web_sys::window() {
                                let _ = win.location().set_href(&r.url);
                            }
                        }
                    });
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let cx = cx_open.clone();
                    let asset_id = open_asset_id.clone();
                    spawn(async move {
                        let path = format!("/v1/file-assets/{asset_id}/url");
                        if let Ok(response) = fetch_json::<UrlResponse>(
                            &cx, "GET", &path, None::<&()>
                        ).await {
                            let _ = platform_bridge::external::open_external_url(
                                &response.url,
                                platform_bridge::external::ExternalPurpose::LearningContent,
                            );
                        }
                    });
                }
            },
            on_delete: None,
        }
    }
}

#[allow(dead_code)]
fn _force_link() -> Element {
    rsx! { FileAssetImage { asset_id: "x".to_string(), alt: "x".to_string() } }
}

// ─── Phase 1c: lesson-attached assignments inline card ───────────────────────

use crate::api::{self as api_mod, AssignmentDto};

#[derive(Clone, Props, PartialEq)]
pub struct LessonAssignmentsCardProps {
    pub api: ApiContext,
    pub course_slug: String,
    pub lesson_id: String,
}

pub fn LessonAssignmentsCard(props: LessonAssignmentsCardProps) -> Element {
    let api = props.api.clone();
    let lid = props.lesson_id.clone();
    // Reactive on the lesson id: the mount site reuses this scope across
    // prev/next navigation, so a plain capture would keep the first lesson's list.
    let assignments = use_resource(use_reactive!(|lid| {
        let api = api.clone();
        async move { api_mod::list_lesson_assignments(&api, &lid).await }
    }));
    let course_slug = props.course_slug.clone();

    rsx! {
        section { class: "lesson-assignments",
            h3 { "Assignments for this lesson" }
            match &*assignments.read_unchecked() {
                Some(Ok(items)) if items.is_empty() => rsx! { p { "None yet." } },
                Some(Ok(items)) => rsx! {
                    ul {
                        for a in items.iter() {
                            { render_lesson_card_row(&course_slug, a) }
                        }
                    }
                },
                Some(Err(e)) => rsx! { p { class: "error", "{e}" } },
                None => rsx! { p { "Loading..." } },
            }
        }
    }
}

fn render_lesson_card_row(course_slug: &str, a: &AssignmentDto) -> Element {
    let id = a.id.clone();
    let title = a.title.clone();
    rsx! {
        li { key: "{id}",
            a { href: format!("/courses/{course_slug}/assignments/{id}"), "{title}" }
            if let Some(d) = a.due_at.as_ref() { span { class: "due", " · due {d}" } }
        }
    }
}
