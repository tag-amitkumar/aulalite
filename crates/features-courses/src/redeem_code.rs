// crates/features-courses/src/redeem_code.rs
use design_system::{Button, ButtonVariant, Card, FormError, Input, Spinner};
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct RedeemCodeProps {
    pub on_submit: EventHandler<String>,
    pub submitting: bool,
    pub error: Option<String>,
}

#[component]
pub fn RedeemCode(props: RedeemCodeProps) -> Element {
    let mut code = use_signal(String::new);
    let on_submit_form = props.on_submit.clone();
    let on_submit_btn = props.on_submit.clone();

    rsx! {
        div { class: "redeem-page workflow-page motion-page",
            Card {
                div { class: "workflow-heading",
                    p { class: "page-kicker", "Enrollment" }
                    h1 { "Redeem an enrollment code" }
                    p { "Paste the code your teacher sent you." }
                }
                form {
                    onsubmit: move |e| {
                        e.prevent_default();
                        on_submit_form.call(code.read().clone());
                    },
                    div { class: "field",
                        Input {
                            value: code.read().clone(),
                            placeholder: "ABCD2345".to_string(),
                            input_type: "text".to_string(),
                            disabled: props.submitting,
                            on_input: move |v: String| code.set(v.to_uppercase()),
                        }
                    }
                    FormError { message: props.error.clone() }
                    div { class: "actions",
                        if props.submitting {
                            Spinner {}
                        } else {
                            Button {
                                label: "Redeem".to_string(),
                                variant: ButtonVariant::Primary,
                                on_click: move |_| on_submit_btn.call(code.read().clone()),
                            }
                        }
                    }
                }
            }
        }
    }
}
