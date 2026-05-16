use design_system::{Button, ButtonVariant, Card, FormError, Input, Spinner};
use dioxus::prelude::*;

#[component]
pub fn ForgotPassword() -> Element {
    let mut email = use_signal(String::new);
    let sent = use_signal(|| false);
    let error = use_signal(|| None::<String>);
    let submitting = use_signal(|| false);

    rsx! {
        div { class: "auth-screen auth-forgot-card",
            Card {
                div { class: "auth-heading-block",
                    p { class: "auth-kicker", "AulaLite Academy" }
                    h1 { class: "auth-title", "Reset your password" }
                    p { class: "auth-subtitle", "We will send a reset link when your account can receive one." }
                }
                if *sent.read() {
                    p { "If an account exists for that email, a reset link has been sent." }
                } else {
                    form {
                        onsubmit: move |event| {
                            event.prevent_default();
                            submit_password_reset(email, sent, error, submitting);
                        },
                        div { class: "field",
                            label { "Email" }
                            Input {
                                value: email.read().clone(),
                                placeholder: "you@example.com".to_string(),
                                input_type: "email".to_string(),
                                disabled: *submitting.read(),
                                on_input: move |value| email.set(value),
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
                                    label: "Send reset link".to_string(),
                                    variant: ButtonVariant::Primary,
                                    on_click: move |_| submit_password_reset(email, sent, error, submitting),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn submit_password_reset(
    email: Signal<String>,
    mut sent: Signal<bool>,
    mut error: Signal<Option<String>>,
    mut submitting: Signal<bool>,
) {
    let email_value = email.read().clone();

    submitting.set(true);
    error.set(None);

    #[cfg(target_arch = "wasm32")]
    {
        use platform_bridge::PlatformBridge;

        wasm_bindgen_futures::spawn_local(async move {
            let bridge = platform_bridge::web::WebBridge;
            match bridge.send_password_reset(&email_value).await {
                Ok(()) => sent.set(true),
                Err(err) => error.set(Some(format!("Could not send reset: {err}"))),
            }
            submitting.set(false);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = email_value;
        sent.set(false);
        error.set(Some(
            "Password reset only available on web in Phase 0".into(),
        ));
        submitting.set(false);
    }
}
