use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ButtonProps {
    pub label: String,
    #[props(default)]
    pub disabled: bool,
    #[props(default)]
    pub variant: ButtonVariant,
    pub on_click: EventHandler<MouseEvent>,
}

#[derive(Clone, PartialEq, Default)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Danger,
}

#[component]
pub fn Button(props: ButtonProps) -> Element {
    let class = match props.variant {
        ButtonVariant::Primary => "ds-button ds-button--primary",
        ButtonVariant::Secondary => "ds-button ds-button--secondary",
        ButtonVariant::Danger => "ds-button ds-button--danger",
    };

    rsx! {
        button {
            class,
            r#type: "button",
            disabled: props.disabled,
            onclick: move |event| props.on_click.call(event),
            "{props.label}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Button;
    use dioxus::prelude::*;

    #[test]
    fn renders_primary_label() {
        fn app() -> Element {
            rsx! {
                Button {
                    label: "Sign in".to_string(),
                    on_click: |_| {},
                }
            }
        }

        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("Sign in"));
        assert!(html.contains("ds-button--primary"));
    }

    #[test]
    fn renders_disabled() {
        fn app() -> Element {
            rsx! {
                Button {
                    label: "X".to_string(),
                    disabled: true,
                    on_click: |_| {},
                }
            }
        }

        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("disabled"));
    }
}
