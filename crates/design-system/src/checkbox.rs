// crates/design-system/src/checkbox.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct CheckboxProps {
    pub checked: bool,
    pub label: String,
    pub on_change: EventHandler<bool>,
    #[props(default = false)]
    pub disabled: bool,
}

#[component]
pub fn Checkbox(props: CheckboxProps) -> Element {
    let on_change = props.on_change.clone();
    rsx! {
        label { class: "checkbox",
            input {
                r#type: "checkbox",
                checked: props.checked,
                disabled: props.disabled,
                onchange: move |evt| {
                    let v = evt.value() == "true" || evt.checked();
                    on_change.call(v);
                },
            }
            span { "{props.label}" }
        }
    }
}
