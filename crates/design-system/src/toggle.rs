// crates/design-system/src/toggle.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ToggleProps {
    pub checked: bool,
    pub label: String,
    pub on_change: EventHandler<bool>,
}

#[component]
pub fn Toggle(props: ToggleProps) -> Element {
    let on_change = props.on_change.clone();
    rsx! {
        label { class: "toggle",
            input {
                r#type: "checkbox",
                role: "switch",
                checked: props.checked,
                onchange: move |evt| on_change.call(evt.checked()),
            }
            span { class: "toggle-slider" }
            span { class: "toggle-label", "{props.label}" }
        }
    }
}
