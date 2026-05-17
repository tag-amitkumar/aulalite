use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct TooltipProps {
    pub label: String,
    pub children: Element,
    #[props(default)]
    pub side: TooltipSide,
}

#[derive(Clone, PartialEq, Default)]
pub enum TooltipSide {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

#[component]
pub fn Tooltip(props: TooltipProps) -> Element {
    let side_class = match props.side {
        TooltipSide::Top => "ds-tooltip ds-tooltip--top",
        TooltipSide::Bottom => "ds-tooltip ds-tooltip--bottom",
        TooltipSide::Left => "ds-tooltip ds-tooltip--left",
        TooltipSide::Right => "ds-tooltip ds-tooltip--right",
    };
    rsx! {
        span { class: "ds-tooltip-wrap",
            {props.children}
            span {
                class: side_class,
                role: "tooltip",
                "{props.label}"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::*;

    #[test]
    fn tooltip_renders_label_and_role() {
        fn app() -> Element {
            rsx! {
                Tooltip {
                    label: "Help".to_string(),
                    span { "hover me" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Help"), "label missing: {html}");
        assert!(html.contains("role=\"tooltip\""), "role missing: {html}");
        assert!(
            html.contains("ds-tooltip--top"),
            "default top class missing: {html}"
        );
    }

    #[test]
    fn tooltip_side_bottom_class_applied() {
        fn app() -> Element {
            rsx! {
                Tooltip {
                    label: "Bottom".to_string(),
                    side: TooltipSide::Bottom,
                    span { "x" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-tooltip--bottom"),
            "bottom class missing: {html}"
        );
    }
}
