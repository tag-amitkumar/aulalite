// crates/shell-web/src/routes/live_session.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::fetch_json;
use features_courses::{CallerRole, LiveRoomShell, SessionStatus};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

#[derive(serde::Deserialize, Clone, Default, PartialEq)]
struct JoinResp {
    state: String,
    transport_mode: String,
    viewer_jwt: Option<String>,
    main_url: Option<String>,
    screen_url: Option<String>,
    instructor_user_id: Option<String>,
    course_title: String,
    scheduled_starts_at: String,
    #[serde(default)]
    has_recording: bool,
}

fn map_status(s: &str) -> SessionStatus {
    match s {
        "scheduled" => SessionStatus::Scheduled,
        "live" => SessionStatus::Live,
        "ended" => SessionStatus::Ended,
        "cancelled" => SessionStatus::Cancelled,
        _ => SessionStatus::Scheduled,
    }
}

#[component]
pub fn LiveSession(slug: String, session_id: String) -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();
    let user_snap = user_ctx.read().clone();

    if user_snap.is_none() {
        nav.push(Route::Login {});
        return rsx! { p { "Redirecting…" } };
    }
    let user = user_snap.unwrap();

    let session_id_for_resource = session_id.clone();
    let join = use_resource(move || {
        let api = api.clone();
        let session_id = session_id_for_resource.clone();
        async move {
            fetch_json::<JoinResp>(
                &api, "POST", &format!("/v1/sessions/{session_id}/join"),
                None::<&()>,
            ).await
        }
    });

    let snap = join.read_unchecked();
    let body: Element = match snap.as_ref() {
        Some(Ok(j)) => {
            let caller_role = if user.is_teacher() {
                CallerRole::Teacher
            } else {
                CallerRole::Student
            };
            rsx! {
                LiveRoomShell {
                    session_id: session_id.clone(),
                    course_slug: slug.clone(),
                    caller_role: caller_role,
                    status: map_status(&j.state),
                    course_title: j.course_title.clone(),
                    instructor_name: j.instructor_user_id.clone(),
                    scheduled_starts_at_iso: j.scheduled_starts_at.clone(),
                    transport_mode: j.transport_mode.clone(),
                    viewer_jwt: j.viewer_jwt.clone(),
                    main_url: j.main_url.clone(),
                    screen_url: j.screen_url.clone(),
                    has_recording: j.has_recording,
                    is_teacher: user.is_teacher(),
                }
            }
        }
        Some(Err(e)) => rsx! { p { class: "error", "Failed to join session: {e}" } },
        None => rsx! { p { "Joining…" } },
    };
    drop(snap);

    body
}
