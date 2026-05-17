use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct InputProps {
    pub value: String,
    #[props(default)]
    pub placeholder: String,
    #[props(default = "text".to_string())]
    pub input_type: String,
    #[props(default)]
    pub disabled: bool,
    #[props(default)]
    pub error: bool,
    #[props(default)]
    pub name: Option<String>,
    #[props(default)]
    pub id: Option<String>,
    pub on_input: EventHandler<String>,
}

#[component]
pub fn Input(props: InputProps) -> Element {
    let class = if props.error {
        "ds-input ds-input--error"
    } else {
        "ds-input"
    };
    rsx! {
        input {
            class,
            r#type: "{props.input_type}",
            value: "{props.value}",
            placeholder: "{props.placeholder}",
            disabled: props.disabled,
            name: props.name.clone().unwrap_or_default(),
            id: props.id.clone().unwrap_or_default(),
            oninput: move |event| props.on_input.call(event.value()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Input;
    use dioxus::prelude::*;

    #[test]
    fn renders_with_placeholder() {
        fn app() -> Element {
            rsx! {
                Input {
                    value: "".to_string(),
                    placeholder: "Email".to_string(),
                    on_input: |_| {},
                }
            }
        }

        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("placeholder=\"Email\""));
        assert!(html.contains("ds-input"));
    }

    #[test]
    fn input_error_state_adds_error_class() {
        fn app() -> Element {
            rsx! {
                Input {
                    value: "".to_string(),
                    placeholder: "Email".to_string(),
                    error: true,
                    on_input: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-input--error"),
            "error class missing: {html}"
        );
    }
}
