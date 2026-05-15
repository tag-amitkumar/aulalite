use design_system::{Button, ButtonVariant, Card, FormError, Input, Spinner};
use dioxus::prelude::*;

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

    rsx! {
        div { class: "auth-screen auth-login-card",
            Card {
                div { class: "auth-heading-block",
                    p { class: "auth-eyebrow", "AulaLite" }
                    h1 { class: "auth-title", "Sign in to AulaLite" }
                }
                form {
                    class: "auth-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        submit_login(email, password, error, submitting, form_success.clone());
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
                    FormError {
                        message: error.read().clone(),
                    }
                    div { class: "actions",
                        if *submitting.read() {
                            Spinner {}
                        } else {
                            Button {
                                label: "Sign in".to_string(),
                                variant: ButtonVariant::Primary,
                                on_click: move |_| {
                                    submit_login(email, password, error, submitting, button_success.clone());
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
) {
    let email_value = email.read().clone();
    let password_value = password.read().clone();

    submitting.set(true);
    error.set(None);

    #[cfg(target_arch = "wasm32")]
    {
        use platform_bridge::PlatformBridge;

        wasm_bindgen_futures::spawn_local(async move {
            let bridge = platform_bridge::web::WebBridge;
            match bridge
                .sign_in_email_password(&email_value, &password_value)
                .await
            {
                Ok(token) => on_success.call(token),
                Err(err) => error.set(Some(format!("Sign in failed: {err}"))),
            }
            submitting.set(false);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (email_value, password_value, on_success);
        error.set(Some("Sign-in only available on web in Phase 0".into()));
        submitting.set(false);
    }
}
