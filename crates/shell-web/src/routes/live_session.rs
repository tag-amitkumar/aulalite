// crates/shell-web/src/routes/live_session.rs
use design_system::{EmptyState, EmptyStateVariant};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::{fetch_json, ApiError};
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::leave_warning::{should_warn_before_leaving, use_warn_before_leaving};
use features_courses::live_room_session::{LiveRoomSession, SessionConfig};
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
    #[serde(default)]
    hls_main_url: Option<String>,
    #[serde(default)]
    hls_screen_url: Option<String>,
    instructor_user_id: Option<String>,
    course_title: String,
    scheduled_starts_at: String,
    #[serde(default)]
    has_recording: bool,
    /// ICE servers the backend computed for this session (public STUN by
    /// default, plus a TURN relay when one is configured). Dropping this on the
    /// floor left every viewer / promoted-student peer on STUN only, so anyone
    /// behind a symmetric NAT failed with no diagnosable cause.
    #[serde(default)]
    ice_servers: Vec<features_courses::live_room_whep::IceServerConfig>,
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

/// The live class page inside the app's usual menu and top bar, like every
/// other page. The first-run tour never opens here (it would cover a class).
#[component]
fn LiveSessionFrame(user: ShellUser, on_signout: EventHandler<()>, children: Element) -> Element {
    rsx! {
        AppShell {
            user,
            on_signout: move |_| on_signout.call(()),
            hide_tour: true,
            {children}
        }
    }
}

#[component]
pub fn LiveSession(slug: String, session_id: String) -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();
    let mut signout = crate::routes::use_signout_action();
    let user_snap = user_ctx.read().clone();

    if user_snap.is_none() {
        nav.push(Route::Login {});
        return rsx! { p { "Redirecting…" } };
    }
    let user = user_snap.unwrap();
    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role,
        is_platform_admin: user.is_platform_admin,
    };

    let session_id_for_resource = session_id.clone();
    let join = use_resource(move || {
        let api = api.clone();
        let session_id = session_id_for_resource.clone();
        async move {
            fetch_json::<JoinResp>(
                &api,
                "POST",
                &format!("/v1/sessions/{session_id}/join"),
                None::<&()>,
            )
            .await
        }
    });

    let snap = join.read_unchecked();
    let body: Element = match snap.as_ref() {
        Some(Ok(j)) => {
            let caller_role = if user.can_teach() {
                CallerRole::Teacher
            } else {
                CallerRole::Student
            };
            rsx! {
                LiveSessionShell {
                    session_id: session_id.clone(),
                    slug: slug.clone(),
                    caller_role: caller_role,
                    status: map_status(&j.state),
                    course_title: j.course_title.clone(),
                    instructor_name: j.instructor_user_id.clone(),
                    scheduled_starts_at_iso: j.scheduled_starts_at.clone(),
                    transport_mode: j.transport_mode.clone(),
                    viewer_jwt: j.viewer_jwt.clone(),
                    main_url: j.main_url.clone(),
                    screen_url: j.screen_url.clone(),
                    hls_main_url: j.hls_main_url.clone(),
                    hls_screen_url: j.hls_screen_url.clone(),
                    has_recording: j.has_recording,
                    is_teacher: user.is_course_staff(),
                    ice_servers: j.ice_servers.clone(),
                }
            }
        }
        // The join window admits people to a class that is live or about to
        // start; 15 minutes after the end it closes for everyone. A finished
        // class still has its replay, and the Recordings tab's "Watch replay"
        // links straight here, so the refusal must not be a dead end. The
        // recording endpoint runs its own access check and no live media is
        // handed out.
        Some(Err(ApiError::Status(400, body))) if body.contains("session window closed") => {
            rsx! {
                ClosedSession {
                    session_id: session_id.clone(),
                    slug: slug.clone(),
                    is_teacher: user.is_course_staff(),
                }
            }
        }
        Some(Err(e)) => rsx! { p { class: "error", "Failed to join session: {e}" } },
        None => rsx! { p { "Joining…" } },
    };
    drop(snap);

    rsx! {
        LiveSessionFrame {
            user: shell_user,
            on_signout: move |_| signout(),
            {body}
        }
    }
}

/// A class outside its join window: finished, or not open yet. Its recording
/// decides which. A 404 means there is nothing to replay, which is also what a
/// class that has not started looks like, so that case says "not open" rather
/// than "ended".
#[component]
fn ClosedSession(session_id: String, slug: String, is_teacher: bool) -> Element {
    let api = use_api();
    let session_id_for_resource = session_id.clone();
    let recording = use_resource(move || {
        let api = api.clone();
        let session_id = session_id_for_resource.clone();
        async move {
            fetch_json::<features_courses::live_room_replay::RecordingDto>(
                &api,
                "GET",
                &format!("/v1/sessions/{session_id}/recording"),
                None::<&()>,
            )
            .await
        }
    });

    let snap = recording.read_unchecked();
    let body: Element = match snap.as_ref() {
        Some(Ok(_)) => rsx! {
            div { class: "live-room-shell",
                features_courses::live_room_replay::LiveRoomReplay {
                    session_id: session_id.clone(),
                    course_title: String::new(),
                    instructor_name: None,
                    is_teacher: is_teacher,
                }
            }
        },
        Some(Err(ApiError::Status(404, _))) => rsx! {
            div { class: "live-room-shell motion-page",
                div { class: "live-room-ended",
                    EmptyState {
                        title: "This class isn't open right now".to_string(),
                        description: "Students can join from 5 minutes before the start time. If the class has already ended, it has no recording.".to_string(),
                        variant: EmptyStateVariant::Subtle,
                        cta: rsx! {
                            a { class: "ds-button ds-button--secondary", href: "/courses/{slug}", "Back to course" }
                        },
                    }
                }
            }
        },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't open this class: {e}" } },
        None => rsx! { p { "Loading…" } },
    };
    drop(snap);

    body
}

/// Wrapper component that owns the `LiveRoomSession` aggregate for the route.
///
/// * Builds a fresh `LiveRoomSession` once per mount and provides it via
///   `use_context_provider::<Signal<LiveRoomSession>>`.
/// * Registers a `use_drop` callback that awaits `session.close()` on route
///   exit so RTC peer connections, media tracks, and the WebSocket release
///   instead of leaking until the browser GCs them.
/// * Delegates rendering to `LiveRoomShell`, which picks the Broadcast / View
///   / Lobby / Replay branch as before.
#[component]
fn LiveSessionShell(
    session_id: String,
    slug: String,
    caller_role: CallerRole,
    status: SessionStatus,
    course_title: String,
    instructor_name: Option<String>,
    scheduled_starts_at_iso: String,
    transport_mode: String,
    viewer_jwt: Option<String>,
    main_url: Option<String>,
    screen_url: Option<String>,
    hls_main_url: Option<String>,
    hls_screen_url: Option<String>,
    has_recording: bool,
    is_teacher: bool,
    ice_servers: Vec<features_courses::live_room_whep::IceServerConfig>,
) -> Element {
    let api = use_api();

    // Build the SessionConfig from the join response + the api signal. The
    // `api_origin` mirrors the API base URL the bridge already resolved;
    // `access_token` is the current JWT held by ApiContext (the live signal
    // ensures the value here reflects the freshest token at construction).
    let config = SessionConfig {
        session_id: session_id.clone(),
        api_origin: api.base_url.clone(),
        access_token: api.id_token.clone(),
        viewer_jwt: viewer_jwt.clone(),
    };

    let session_signal: Signal<LiveRoomSession> =
        use_signal(|| LiveRoomSession::new(config.clone(), api.clone()));

    // Provide the session aggregate to descendant components (LiveRoomView,
    // LiveRoomBroadcast). They read it via `try_consume_context` and route
    // their socket / WHIP / WHEP work through the session.
    use_context_provider(|| session_signal);

    // Hand the backend-issued ICE servers down the same way. `LiveRoomShell`
    // sits between this wrapper and `LiveRoomView` and forwards only the media
    // props it already knew about, so the list travels as a context value
    // rather than a prop chain. `LiveRoomView` reads it for every WHEP viewer
    // and for the promoted-student audio WHIP; an empty list leaves the
    // STUN-only defaults in place, so nothing changes until TURN is configured.
    let session_ice = features_courses::live_room_whep::SessionIceServers(ice_servers);
    use_context_provider(|| session_ice);

    // Leaving the page while broadcasting ends the class video for every
    // student, so the browser asks "Leave site?" first (menu links, Back,
    // reload, closing the tab). Students just leave.
    use_warn_before_leaving(move || {
        #[cfg(target_arch = "wasm32")]
        let publishing = session_signal
            .try_peek()
            .map(|session| session.publisher_pc().is_some())
            .unwrap_or(false);
        #[cfg(not(target_arch = "wasm32"))]
        let publishing = false;
        should_warn_before_leaving(is_teacher, publishing)
    });

    // Awaited cleanup on route exit. `use_drop` runs at component unmount
    // (which happens on route change). We spawn a wasm task that takes the
    // session out of its signal and awaits `close()` so the WebSocket and
    // RTC PeerConnections release deterministically — WITHOUT holding the
    // signal write guard across the teardown awaits (a guard held across
    // `.await` panics the whole UI when any concurrent task touches the
    // same signal; see `live_room_session::take_and_close`).
    let session_for_drop = session_signal;
    use_drop(move || {
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                features_courses::live_room_session::take_and_close(session_for_drop).await;
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = session_for_drop;
        }
    });

    rsx! {
        LiveRoomShell {
            session_id: session_id.clone(),
            course_slug: slug.clone(),
            caller_role: caller_role,
            status: status,
            course_title: course_title.clone(),
            instructor_name: instructor_name.clone(),
            scheduled_starts_at_iso: scheduled_starts_at_iso.clone(),
            transport_mode: transport_mode.clone(),
            viewer_jwt: viewer_jwt.clone(),
            main_url: main_url.clone(),
            screen_url: screen_url.clone(),
            hls_main_url: hls_main_url.clone(),
            hls_screen_url: hls_screen_url.clone(),
            has_recording: has_recording,
            is_teacher: is_teacher,
        }
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use features_courses::app_shell::ShellUser;

    #[test]
    fn live_class_page_shows_the_app_menu() {
        fn app() -> Element {
            rsx! {
                LiveSessionFrame {
                    user: ShellUser {
                        display_name: "QA Teacher".into(),
                        email: "t@x".into(),
                        tenant_role: Some(core_types::TenantRole::Teacher),
                        is_platform_admin: false,
                    },
                    on_signout: |_| {},
                    p { "Joining…" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        // The same menu and top bar as every other page, around the class.
        for label in [
            "Dashboard",
            "My Courses",
            "Calendar",
            "Notifications",
            "Sign out",
        ] {
            assert!(html.contains(label), "{label} missing: {html}");
        }
        assert!(html.contains("app-side"), "{html}");
        assert!(html.contains("app-topbar"), "{html}");
        assert!(html.contains("Joining…"), "{html}");
    }
}
