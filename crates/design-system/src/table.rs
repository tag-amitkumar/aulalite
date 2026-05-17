use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct TableProps {
    /// The <thead> row. Caller provides <th> children inside the slot.
    pub head: Element,
    /// The <tbody> rows. Caller provides <tr><td>... children.
    pub body: Element,
    #[props(default)]
    pub compact: bool,
    #[props(default)]
    pub sticky_header: bool,
}

#[component]
pub fn Table(props: TableProps) -> Element {
    let mut class = String::from("ds-table");
    if props.compact {
        class.push_str(" ds-table--compact");
    }
    if props.sticky_header {
        class.push_str(" ds-table--sticky-head");
    }
    rsx! {
        table { class: "{class}",
            thead { {props.head} }
            tbody { {props.body} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_renders_default_class() {
        fn app() -> Element {
            rsx! {
                Table {
                    head: rsx! { tr { th { "A" } } },
                    body: rsx! { tr { td { "1" } } },
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-table"));
        assert!(html.contains("<thead>"));
        assert!(html.contains("<tbody>"));
    }

    #[test]
    fn table_compact_renders_class() {
        fn app() -> Element {
            rsx! {
                Table {
                    compact: true,
                    head: rsx! { tr { th { "A" } } },
                    body: rsx! { tr { td { "1" } } },
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-table--compact"));
    }

    #[test]
    fn table_sticky_header_renders_class() {
        fn app() -> Element {
            rsx! {
                Table {
                    sticky_header: true,
                    head: rsx! { tr { th { "A" } } },
                    body: rsx! { tr { td { "1" } } },
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-table--sticky-head"));
    }
}
