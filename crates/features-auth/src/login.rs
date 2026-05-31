#[allow(unused_imports)]
use design_system::{
    use_toast_sender, Button, ButtonVariant, Card, Field, FormError, Input, Loading, PageHeader,
    PageHeaderVariant, ToastLevel, ToastSender,
};
use dioxus::prelude::*;
#[allow(unused_imports)]
use features_courses::api::{self, ApiContext};

pub mod login_internals {
    pub enum LocalAttempt {
        Ok(String),
        Err(String),
    }

    pub enum LoginOutcome {
        Token(String),
        Err(String),
    }

    pub fn decide_outcome(
        local: LocalAttempt,
        firebase: Option<Result<String, String>>,
    ) -> LoginOutcome {
        match local {
            LocalAttempt::Ok(token) => LoginOutcome::Token(token),
            LocalAttempt::Err(_) => match firebase {
                Some(Ok(token)) => LoginOutcome::Token(token),
                Some(Err(msg)) => LoginOutcome::Err(format!("Sign in failed: {msg}")),
                None => LoginOutcome::Err("Sign in failed".into()),
            },
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct LoginProps {
    pub on_success: EventHandler<String>,
}

#[component]
pub fn Login(props: LoginProps) -> Element {
    let mut email = use_signal(String::new);
    let mut password = use_signal(String::new);
    let error = use_signal(|| None::<String>);
    let submitting = use_signal(|| false);
    let form_success = props.on_success.clone();
    let toast = use_toast_sender();

    // Read the ApiContext from the Signal at component-render time.
    // Hooks (use_api) must run during render, not inside async blocks.
    #[cfg(target_arch = "wasm32")]
    let api_ctx = api::use_api();
    #[cfg(not(target_arch = "wasm32"))]
    let api_ctx = ApiContext {
        base_url: api::native_api_base_url(),
        id_token: String::new(),
    };

    rsx! {
        div { class: "auth-screen auth-login-card",
            Card {
                PageHeader {
                    kicker: "AulaLite Academy".to_string(),
                    title: "Sign in to the academy".to_string(),
                    subtitle: "Live classes, assignments, schedules, and course operations in one polished workspace.".to_string(),
                    variant: PageHeaderVariant::Hero,
                }
                form {
                    class: "auth-form",
                    onsubmit: {
                        let api_ctx = api_ctx.clone();
                        move |event| {
                            event.prevent_default();
                            submit_login(email, password, error, submitting, form_success.clone(), api_ctx.clone(), toast);
                        }
                    },
                    Field {
                        label: "Email".to_string(),
                        for_id: Some("login-email".to_string()),
                        Input {
                            id: Some("login-email".to_string()),
                            value: email.read().clone(),
                            placeholder: "you@example.com".to_string(),
                            input_type: "email".to_string(),
                            disabled: *submitting.read(),
                            error: error.read().is_some(),
                            on_input: move |value| email.set(value),
                        }
                    }
                    Field {
                        label: "Password".to_string(),
                        for_id: Some("login-password".to_string()),
                        Input {
                            id: Some("login-password".to_string()),
                            value: password.read().clone(),
                            placeholder: "Your password".to_string(),
                            input_type: "password".to_string(),
                            disabled: *submitting.read(),
                            error: error.read().is_some(),
                            on_input: move |value| password.set(value),
                        }
                    }
                    FormError { message: error.read().clone() }
                    div { class: "actions",
                        if *submitting.read() {
                            Loading { message: "Signing in…".to_string() }
                        } else {
                            Button {
                                label: "Sign in".to_string(),
                                variant: ButtonVariant::Primary,
                                button_type: "submit".to_string(),
                                disabled: *submitting.read(),
                                on_click: move |_| {},
                            }
                        }
                    }
                }
                nav { class: "auth-links",
                    a { class: "auth-link", href: "/signup", "Create an account" }
                    a { class: "auth-link", href: "/forgot", "Forgot your password?" }
                }
            }
        }
    }
}

fn submit_login(
    email: Signal<String>,
    password: Signal<String>,
    mut error: Signal<Option<String>>,
    mut submitting: Signal<bool>,
    on_success: EventHandler<String>,
    api_ctx: ApiContext,
    #[allow(unused_mut)] mut toast: ToastSender,
) {
    let email_value = email.read().clone();
    let password_value = password.read().clone();

    submitting.set(true);
    error.set(None);

    #[cfg(target_arch = "wasm32")]
    {
        use login_internals::{decide_outcome, LocalAttempt, LoginOutcome};
        use platform_bridge::PlatformBridge;

        wasm_bindgen_futures::spawn_local(async move {
            let local = match api::local_login(&api_ctx, &email_value, &password_value).await {
                Ok(resp) => LocalAttempt::Ok(resp.id_token),
                Err(e) => LocalAttempt::Err(e),
            };
            // Persist a successful local-login token so a full page reload keeps
            // the dev session (Firebase persists its own in IndexedDB; the bypass
            // token does not). Cleared on sign-out, self-healed if it goes stale.
            if let LocalAttempt::Ok(ref token) = local {
                platform_bridge::web::persist_local_token(token);
            }
            let firebase = match &local {
                LocalAttempt::Ok(_) => None,
                LocalAttempt::Err(_) => {
                    let bridge = platform_bridge::web::WebBridge;
                    Some(
                        bridge
                            .sign_in_email_password(&email_value, &password_value)
                            .await
                            .map_err(|e| format!("{e}")),
                    )
                }
            };
            match decide_outcome(local, firebase) {
                LoginOutcome::Token(token) => on_success.call(token),
                LoginOutcome::Err(msg) => {
                    // Surface server-side signin failures as a transient toast in
                    // addition to the inline FormError. Client-side field validation
                    // (e.g. empty inputs) is handled by FormError only.
                    toast.push(ToastLevel::Danger, "Sign-in failed", msg.clone());
                    error.set(Some(msg));
                }
            }
            submitting.set(false);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        use login_internals::{decide_outcome, LocalAttempt, LoginOutcome};
        use platform_bridge::PlatformBridge;

        dioxus::prelude::spawn(async move {
            // Same precedence as web: try the backend local-login bypass first,
            // then fall back to Firebase (here via the native REST bridge).
            let local = match api::local_login(&api_ctx, &email_value, &password_value).await {
                Ok(resp) => LocalAttempt::Ok(resp.id_token),
                Err(e) => LocalAttempt::Err(e),
            };
            let firebase = match &local {
                LocalAttempt::Ok(_) => None,
                LocalAttempt::Err(_) => {
                    let bridge = platform_bridge::native::NativeBridge;
                    Some(
                        bridge
                            .sign_in_email_password(&email_value, &password_value)
                            .await
                            .map_err(|e| format!("{e}")),
                    )
                }
            };
            match decide_outcome(local, firebase) {
                LoginOutcome::Token(token) => on_success.call(token),
                LoginOutcome::Err(msg) => {
                    toast.push(ToastLevel::Danger, "Sign-in failed", msg.clone());
                    error.set(Some(msg));
                }
            }
            submitting.set(false);
        });
    }
}
