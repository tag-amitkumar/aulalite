use dioxus::prelude::*;
use features_auth::{ForgotPassword, Login, Signup};

#[derive(Clone, PartialEq)]
enum Route {
    Login,
    Signup,
    Forgot,
    Dashboard { token: String },
}

fn main() {
    dioxus::launch(App);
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
                            div { class: "dashboard",
                                h1 { "Welcome to AulaLite" }
                                p { "You are signed in." }
                                details {
                                    summary { "Debug: ID token (truncated)" }
                                    code { "{token_preview}..." }
                                }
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
