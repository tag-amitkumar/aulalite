// crates/features-courses/src/first_name_prompt.rs
//! One-time "What should we call you?" prompt on the dashboard, shown until
//! the user has saved a first name. Closing it only hides it for this visit;
//! it is asked again next time until a name is saved.

use design_system::{Button, ButtonVariant, Field, Input, Modal, ModalSize, Spinner};
use dioxus::prelude::*;

use crate::api::ApiError;

/// What to tell the user when saving their first name failed: the server's
/// reason for a rejected name, otherwise a retry hint.
pub fn save_error_message(err: &ApiError) -> String {
    const MESSAGES: [(&str, &str); 4] = [
        (
            "not your email address",
            "Enter your name, not your email address.",
        ),
        ("first name is required", "Please enter your first name."),
        (
            "must be at most",
            "Use at most 40 characters for your first name.",
        ),
        (
            "invalid characters",
            "That name contains characters we can't save.",
        ),
    ];
    if let ApiError::Status(400, body) = err {
        for (reason, message) in MESSAGES {
            if body.contains(reason) {
                return message.to_string();
            }
        }
    }
    "Couldn't save your name. Please try again.".to_string()
}

#[derive(Props, Clone, PartialEq)]
pub struct FirstNamePromptProps {
    pub open: bool,
    pub on_close: EventHandler<()>,
    /// Called with what the user typed (trimmed, never empty). The server
    /// keeps its first word.
    pub on_save: EventHandler<String>,
    #[props(default)]
    pub saving: bool,
    /// Message from a failed save, shown under the field.
    #[props(default)]
    pub error: Option<String>,
}

#[component]
pub fn FirstNamePrompt(props: FirstNamePromptProps) -> Element {
    let mut name = use_signal(String::new);
    let mut missing = use_signal(|| false);
    let on_save = props.on_save;
    let mut submit = move || {
        let value = name.read().trim().to_string();
        if value.is_empty() {
            missing.set(true);
            return;
        }
        missing.set(false);
        on_save.call(value);
    };
    let message = if *missing.read() {
        Some("Please enter your first name.".to_string())
    } else {
        props.error.clone()
    };

    rsx! {
        Modal {
            open: props.open,
            title: "What should we call you?".to_string(),
            on_close: props.on_close,
            size: ModalSize::Small,
            form {
                class: "first-name-form",
                onsubmit: move |evt: FormEvent| {
                    evt.prevent_default();
                    submit();
                },
                p { class: "muted", "We'll use your first name on your dashboard." }
                Field {
                    label: "First name".to_string(),
                    for_id: "first-name-input".to_string(),
                    Input {
                        id: "first-name-input".to_string(),
                        name: "first_name".to_string(),
                        value: name.read().clone(),
                        placeholder: "e.g. Shivam".to_string(),
                        input_type: "text".to_string(),
                        autocomplete: "given-name".to_string(),
                        required: true,
                        disabled: props.saving,
                        on_input: move |v| name.set(v),
                    }
                }
                if let Some(e) = &message {
                    div { class: "form-error", role: "alert", "aria-live": "assertive", "{e}" }
                }
                div { class: "actions",
                    if props.saving {
                        Spinner {}
                    } else {
                        Button {
                            label: "Save".to_string(),
                            variant: ButtonVariant::Primary,
                            on_click: move |_| submit(),
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(open: bool, error: Option<&'static str>) -> String {
        #[derive(Props, Clone, PartialEq)]
        struct HarnessProps {
            open: bool,
            error: Option<&'static str>,
        }
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            rsx! {
                FirstNamePrompt {
                    open: props.open,
                    on_close: |_| {},
                    on_save: |_: String| {},
                    error: props.error.map(str::to_string),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(Harness, HarnessProps { open, error });
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    #[test]
    fn prompt_asks_what_to_call_the_user() {
        let html = render(true, None);
        assert!(html.contains("What should we call you?"), "{html}");
        assert!(html.contains("First name"), "{html}");
        assert!(html.contains("first-name-input"), "{html}");
        assert!(html.contains("Save"), "{html}");
    }

    #[test]
    fn prompt_shows_a_failed_save() {
        let html = render(true, Some("enter your name, not your email address"));
        assert!(
            html.contains("enter your name, not your email address"),
            "{html}"
        );
    }

    #[test]
    fn closed_prompt_renders_nothing() {
        let html = render(false, None);
        assert!(!html.contains("What should we call you?"), "{html}");
    }

    #[test]
    fn save_error_message_explains_the_rejection() {
        let rejected = |message: &str| {
            save_error_message(&ApiError::Status(
                400,
                format!(r#"{{"error":"{message}"}}"#),
            ))
        };
        assert_eq!(
            rejected("enter your name, not your email address"),
            "Enter your name, not your email address."
        );
        assert_eq!(
            rejected("first name is required"),
            "Please enter your first name."
        );
        assert_eq!(
            rejected("first name must be at most 40 characters"),
            "Use at most 40 characters for your first name."
        );
        assert_eq!(
            rejected("first name contains invalid characters"),
            "That name contains characters we can't save."
        );
        assert_eq!(
            save_error_message(&ApiError::Network("offline".into())),
            "Couldn't save your name. Please try again."
        );
    }
}
