// crates/design-system/src/select.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct SelectProps {
    pub value: String,
    pub options: Vec<SelectOption>,
    pub on_change: EventHandler<String>,
    #[props(default = false)]
    pub disabled: bool,
}

#[component]
pub fn Select(props: SelectProps) -> Element {
    rsx! {
        select {
            class: "ds-select",
            value: "{props.value}",
            disabled: props.disabled,
            onchange: move |evt| props.on_change.call(evt.value()),
            for opt in &props.options {
                option { value: "{opt.value}", "{opt.label}" }
            }
        }
    }
}
