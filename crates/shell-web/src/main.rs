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
                }
            }
        }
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
