use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct CardProps {
    pub children: Element,
}

#[component]
pub fn Card(props: CardProps) -> Element {
    rsx! {
        div { class: "ds-card", {props.children} }
    }
}

#[cfg(test)]
mod tests {
    use super::Card;
    use dioxus::prelude::*;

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
}
