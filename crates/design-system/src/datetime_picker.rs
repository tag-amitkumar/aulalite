// crates/design-system/src/datetime_picker.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct DateTimePickerProps {
    pub value: String,
    pub on_change: EventHandler<String>,
    #[props(default = false)]
    pub disabled: bool,
}

#[component]
pub fn DateTimePicker(props: DateTimePickerProps) -> Element {
    let h = props.on_change.clone();
    rsx! {
        input {
            r#type: "datetime-local",
            class: "ds-datetime",
            value: "{props.value}",
            disabled: props.disabled,
            oninput: move |evt| h.call(evt.value()),
        }
    }
}
