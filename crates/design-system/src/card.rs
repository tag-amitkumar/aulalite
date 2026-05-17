use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct CardProps {
    pub children: Element,
    /// When set, the card becomes a clickable surface with hover affordance.
    #[props(default)]
    pub on_click: Option<EventHandler<MouseEvent>>,
    #[props(default)]
    pub variant: CardVariant,
}

#[derive(Clone, PartialEq, Default)]
pub enum CardVariant {
    #[default]
    Default,
    Accent,
    Danger,
}

#[component]
pub fn Card(props: CardProps) -> Element {
    let mut class = String::from("ds-card");
    match props.variant {
        CardVariant::Default => {}
        CardVariant::Accent => class.push_str(" ds-card--accent"),
        CardVariant::Danger => class.push_str(" ds-card--danger"),
    }
    if props.on_click.is_some() {
        class.push_str(" ds-card--clickable");
    }

    if let Some(on_click) = props.on_click {
        rsx! {
            div {
                class: "{class}",
                role: "button",
                tabindex: "0",
                onclick: move |evt| on_click.call(evt),
                {props.children}
            }
        }
    } else {
        rsx! {
            div {
                class: "{class}",
                {props.children}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::VirtualDom;

    #[test]
    fn renders_children_inside_card_div() {
        fn app() -> Element {
            rsx! { Card { p { "hello" } } }
        }

        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("ds-card"));
        assert!(html.contains("hello"));
    }

    #[test]
    fn card_renders_default_class() {
        fn app() -> Element {
            rsx! {
                Card { div { "body" } }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-card"), "ds-card class missing: {html}");
    }

    #[test]
    fn card_accent_variant_renders_class() {
        fn app() -> Element {
            rsx! {
                Card {
                    variant: CardVariant::Accent,
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-card--accent"),
            "ds-card--accent class missing: {html}"
        );
    }

    #[test]
    fn card_clickable_renders_class_when_on_click_set() {
        fn app() -> Element {
            rsx! {
                Card {
                    on_click: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-card--clickable"),
            "ds-card--clickable class missing: {html}"
        );
    }
}
