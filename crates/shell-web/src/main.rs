use dioxus::prelude::*;
use features_auth::{ForgotPassword, Login, Signup};
use features_courses::accept_invite::{AcceptInvite, AcceptState};
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::course_detail::CourseDetail;
use features_courses::course_list::CourseList;
use features_courses::course_create::CourseCreate;
use features_courses::dashboard::Dashboard;
use features_courses::redeem_code::RedeemCode;
use features_courses::schedule_view::ScheduleView;
use features_courses::api::ApiContext;
use features_courses::assignment_list::AssignmentList;
use features_courses::assignment_editor::AssignmentEditor;
use features_courses::assignment_detail::AssignmentDetail;
use features_courses::submissions_grading_table::SubmissionsGradingTable;
use features_courses::{LiveRoomShell, CallerRole, SessionStatus};

#[derive(Clone, PartialEq)]
enum Route {
    Login,
    Signup,
    Forgot,
    Dashboard { token: String },
    AcceptInvite { token: String },
    CourseList,
    CourseNew,
    CourseDetail { slug: String },
    Redeem,
    MySchedule,
    // /courses/:slug/sessions/:session_id
    LiveSession { slug: String, session_id: String },
    // Phase 1c
    AssignmentList { slug: String },
    AssignmentNew { slug: String },
    AssignmentDetail { slug: String, id: String },
    AssignmentEdit { slug: String, id: String },
    AssignmentGrade { slug: String, id: String },
}

fn main() {
    dioxus::launch(App);
}

fn placeholder_user() -> ShellUser {
    ShellUser {
        display_name: "User".to_string(),
        email: "user@example.com".to_string(),
        tenant_role: None,
        is_platform_admin: false,
    }
}

#[component]
fn App() -> Element {
    let mut route = use_signal(|| Route::Login);
    let current_route = route.read().clone();

    rsx! {
        div { class: "app-shell",
            header { class: "app-header",
                strong { "AulaLite" }
                nav {
                    if !matches!(&current_route, Route::Login) {
                        a {
                            href: "#",
                            onclick: move |event| {
                                event.prevent_default();
                                route.set(Route::Login);
                            },
                            "Sign in"
                        }
                    }
                    if !matches!(&current_route, Route::Signup) {
                        a {
                            href: "#",
                            onclick: move |event| {
                                event.prevent_default();
                                route.set(Route::Signup);
                            },
                            "Create account"
                        }
                    }
                    if !matches!(&current_route, Route::Forgot) {
                        a {
                            href: "#",
                            onclick: move |event| {
                                event.prevent_default();
                                route.set(Route::Forgot);
                            },
                            "Forgot?"
                        }
                    }
                }
            }
            main {
                match current_route {
                    Route::Login => rsx! {
                        Login {
                            on_success: move |token| route.set(Route::Dashboard { token }),
                        }
                    },
                    Route::Signup => rsx! {
                        Signup {
                            on_success: move |token| route.set(Route::Dashboard { token }),
                        }
                    },
                    Route::Forgot => rsx! {
                        ForgotPassword {}
                    },
                    Route::Dashboard { token } => {
                        let token_preview = token.chars().take(40).collect::<String>();

                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                Dashboard {
                                    display_name: "User".to_string(),
                                    courses: vec![],
                                    upcoming_count: 0usize,
                                }
                                details {
                                    summary { "Debug: ID token (truncated)" }
                                    code { "{token_preview}..." }
                                }
                            }
                        }
                    },
                    Route::AcceptInvite { token } => rsx! {
                        AcceptInvite {
                            state: AcceptState::Failure {
                                reason: format!("Invite flow not yet wired (token: {}…)", token.chars().take(8).collect::<String>()),
                            },
                        }
                    },
                    Route::CourseList => rsx! {
                        AppShell {
                            user: placeholder_user(),
                            on_signout: move |_| route.set(Route::Login),
                            CourseList {
                                courses: vec![],
                                can_create: false,
                                on_create_clicked: move |_| route.set(Route::CourseNew),
                            }
                        }
                    },
                    Route::CourseNew => rsx! {
                        AppShell {
                            user: placeholder_user(),
                            on_signout: move |_| route.set(Route::Login),
                            CourseCreate {
                                on_created: move |slug: String| route.set(Route::CourseDetail { slug }),
                                create_fn: move |(_t, _d, cb): (String, String, EventHandler<Result<String, String>>)| {
                                    cb.call(Err("Course creation API not yet wired".to_string()));
                                },
                            }
                        }
                    },
                    Route::CourseDetail { slug } => {
                        let title = slug.clone();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                CourseDetail {
                                    course_title: title,
                                    course_status: "draft".to_string(),
                                    course_cover_asset_id: None,
                                    can_admin: false,
                                    active_tab: "outline".to_string(),
                                    on_tab_change: move |_| {},
                                    div { "Course content not yet wired." }
                                }
                            }
                        }
                    },
                    Route::Redeem => rsx! {
                        AppShell {
                            user: placeholder_user(),
                            on_signout: move |_| route.set(Route::Login),
                            RedeemCode {
                                on_submit: move |_code: String| {},
                                submitting: false,
                                error: None,
                            }
                        }
                    },
                    Route::MySchedule => rsx! {
                        AppShell {
                            user: placeholder_user(),
                            on_signout: move |_| route.set(Route::Login),
                            ScheduleView {
                                entries: vec![],
                                on_cancel: move |_id: String| {},
                                on_reschedule: move |_id: String| {},
                            }
                        }
                    },
                    Route::LiveSession { slug, session_id } => rsx! {
                        LiveSessionPage { slug: slug.clone(), session_id: session_id.clone() }
                    },
                    Route::AssignmentList { slug } => {
                        let api = use_context::<ApiContext>();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                AssignmentList {
                                    api: api,
                                    course_slug: slug.clone(),
                                    course_id: String::new(),
                                    is_teacher: false,
                                }
                            }
                        }
                    },
                    Route::AssignmentNew { slug } => {
                        let api = use_context::<ApiContext>();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                AssignmentEditor {
                                    api: api,
                                    course_slug: slug.clone(),
                                    course_id: String::new(),
                                    initial: None,
                                }
                            }
                        }
                    },
                    Route::AssignmentDetail { slug, id } => {
                        let api = use_context::<ApiContext>();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                AssignmentDetail {
                                    api: api,
                                    assignment_id: id.clone(),
                                    course_slug: slug.clone(),
                                    current_user_id: String::new(),
                                    is_teacher: false,
                                }
                            }
                        }
                    },
                    Route::AssignmentEdit { slug, id: _id } => {
                        let api = use_context::<ApiContext>();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                AssignmentEditor {
                                    api: api,
                                    course_slug: slug.clone(),
                                    course_id: String::new(),
                                    initial: None,
                                }
                            }
                        }
                    },
                    Route::AssignmentGrade { slug: _slug, id } => {
                        let _api = use_context::<ApiContext>();
                        // SubmissionsGradingTable needs an AssignmentDto, which requires
                        // fetching the assignment first. This is a wiring placeholder —
                        // proper implementation should wrap with use_resource(get_assignment)
                        // and pass the result into the component. For now, render a
                        // not-yet-wired message since constructing a fake AssignmentDto
                        // would be misleading.
                        let aid = id.clone();
                        rsx! {
                            AppShell {
                                user: placeholder_user(),
                                on_signout: move |_| route.set(Route::Login),
                                p { "Grading view for assignment {aid} — wiring placeholder." }
                            }
                        }
                    },
                }
            }
        }
    }
}

// ── Live Session Page ────────────────────────────────────────────────────────

#[derive(Props, Clone, PartialEq)]
struct LiveSessionPageProps {
    slug: String,
    session_id: String,
}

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

#[component]
fn LiveSessionPage(props: LiveSessionPageProps) -> Element {
    use features_courses::api::fetch_json;

    let cx = use_context::<ApiContext>();
    let session_id = props.session_id.clone();

    let join = use_resource(move || {
        let cx = cx.clone();
        let session_id = session_id.clone();
        async move {
            fetch_json::<JoinResp>(
                &cx, "POST", &format!("/v1/sessions/{session_id}/join"),
                None::<&()>,
            ).await
        }
    });

    match &*join.read_unchecked() {
        Some(Ok(payload)) => {
            let status = match payload.state.as_str() {
                "lobby"     => SessionStatus::Scheduled,
                "live"      => SessionStatus::Live,
                "ended"     => SessionStatus::Ended,
                "cancelled" => SessionStatus::Cancelled,
                _           => SessionStatus::Scheduled,
            };
            let role = CallerRole::Student;
            rsx! {
                LiveRoomShell {
                    session_id: props.session_id.clone(),
                    course_slug: props.slug.clone(),
                    caller_role: role,
                    status: status,
                    course_title: payload.course_title.clone(),
                    instructor_name: None,
                    scheduled_starts_at_iso: payload.scheduled_starts_at.clone(),
                    transport_mode: payload.transport_mode.clone(),
                    viewer_jwt: payload.viewer_jwt.clone(),
                    main_url: payload.main_url.clone(),
                    screen_url: payload.screen_url.clone(),
                    has_recording: payload.has_recording,
                    is_teacher: false,
                }
            }
        }
        Some(Err(_)) => rsx! { div { class: "form-error", "Couldn't join session." } },
        None => rsx! { div { "Loading session…" } },
    }
}

#[cfg(test)]
mod tests {
    use super::App;
    use dioxus::prelude::*;

    #[test]
    fn app_renders_auth_shell_navigation() {
        let mut vdom = VirtualDom::new(App);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("AulaLite"));
        assert!(html.contains("Create account"));
        assert!(html.contains("Forgot?"));
    }
}
