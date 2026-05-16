use design_system::{Button, ButtonVariant, Card, FormError, Input, Spinner};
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
    let button_success = props.on_success.clone();

    // Read the ApiContext from the Signal at component-render time.
    // Hooks (use_api) must run during render, not inside async blocks.
    #[cfg(target_arch = "wasm32")]
    let api_ctx = api::use_api();
    #[cfg(not(target_arch = "wasm32"))]
    let api_ctx = ApiContext {
        base_url: String::new(),
        id_token: String::new(),
    };

    rsx! {
        div { class: "auth-screen auth-login-card",
            Card {
                div { class: "auth-heading-block",
                    p { class: "auth-kicker", "AulaLite Academy" }
                    h1 { class: "auth-title", "Sign in to the academy" }
                    p { class: "auth-subtitle", "Live classes, assignments, schedules, and course operations in one polished workspace." }
                }
                form {
                    class: "auth-form",
                    onsubmit: {
                        let api_ctx = api_ctx.clone();
                        move |event| {
                            event.prevent_default();
                            submit_login(email, password, error, submitting, form_success.clone(), api_ctx.clone());
                        }
                    },
                    div { class: "field",
                        label { class: "field-label", "Email" }
                        Input {
                            value: email.read().clone(),
                            placeholder: "you@example.com".to_string(),
                            input_type: "email".to_string(),
                            disabled: *submitting.read(),
                            on_input: move |value| email.set(value),
                        }
                    }
                    div { class: "field",
                        label { class: "field-label", "Password" }
                        Input {
                            value: password.read().clone(),
                            placeholder: "Your password".to_string(),
                            input_type: "password".to_string(),
                            disabled: *submitting.read(),
                            on_input: move |value| password.set(value),
                        }
                    }
                    FormError { message: error.read().clone() }
                    div { class: "actions",
                        if *submitting.read() {
                            Spinner {}
                        } else {
                            Button {
                                label: "Sign in".to_string(),
                                variant: ButtonVariant::Primary,
                                on_click: {
                                    let api_ctx = api_ctx.clone();
                                    move |_| {
                                        submit_login(email, password, error, submitting, button_success.clone(), api_ctx.clone());
                                    }
                                },
                            }
                        }
                    }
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
                LoginOutcome::Err(msg) => error.set(Some(msg)),
            }
            submitting.set(false);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (email_value, password_value, on_success, api_ctx);
        error.set(Some("Sign-in only available on web in Phase 0".into()));
        submitting.set(false);
    }
}
