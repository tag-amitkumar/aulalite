use dioxus::prelude::*;

#[test]
fn login_renders_email_password_and_submit_controls() {
    fn app() -> Element {
        rsx! {
            features_auth::Login {
                on_success: |_| {},
            }
        }
    }

    let mut vdom = VirtualDom::new(app);
    vdom.rebuild_in_place();
    let html = dioxus_ssr::render(&vdom);

    assert!(html.contains("Sign in to AulaLite"));
    assert!(html.contains("placeholder=\"you@example.com\""));
    assert!(html.contains("type=\"password\""));
    assert!(html.contains("Sign in"));
    assert!(html.contains("auth-login-card"));
    assert!(html.contains("auth-title"));
    assert!(html.contains("auth-form"));
    assert!(html.contains("field-label"));
}
