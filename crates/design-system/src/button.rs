use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ButtonProps {
    pub label: String,
    #[props(default)]
    pub disabled: bool,
    #[props(default)]
    pub variant: ButtonVariant,
    pub on_click: EventHandler<MouseEvent>,
    /// Optional icon glyph rendered before the label.
    #[props(default)]
    pub leading_icon: Option<Element>,
    /// `type` attribute. Defaults to "button"; pass "submit" inside forms.
    #[props(default = "button".to_string())]
    pub button_type: String,
}

#[derive(Clone, PartialEq, Default)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Danger,
    Ghost,
    Link,
}

#[component]
pub fn Button(props: ButtonProps) -> Element {
    let class = match props.variant {
        ButtonVariant::Primary => "ds-button ds-button--primary",
        ButtonVariant::Secondary => "ds-button ds-button--secondary",
        ButtonVariant::Danger => "ds-button ds-button--danger",
        ButtonVariant::Ghost => "ds-button ds-button--ghost",
        ButtonVariant::Link => "ds-button ds-button--link",
    };

    rsx! {
        button {
            class,
            r#type: "{props.button_type}",
            disabled: props.disabled,
            onclick: move |event| props.on_click.call(event),
            if let Some(icon) = &props.leading_icon {
                span { class: "ds-button-icon", {icon.clone()} }
            }
            "{props.label}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Button, ButtonVariant};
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

    #[test]
    fn ghost_variant_renders_class() {
        fn app() -> Element {
            rsx! {
                Button { label: "G".to_string(), variant: ButtonVariant::Ghost, on_click: |_| {} }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-button--ghost"),
            "ghost class missing: {html}"
        );
    }

    #[test]
    fn link_variant_renders_class() {
        fn app() -> Element {
            rsx! {
                Button { label: "L".to_string(), variant: ButtonVariant::Link, on_click: |_| {} }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-button--link"),
            "link class missing: {html}"
        );
    }
}
