// crates/design-system/src/tabs.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq, Default)]
pub struct Tab {
    pub key: String,
    pub label: String,
    pub disabled: bool,
}

#[derive(Props, Clone, PartialEq)]
pub struct TabsProps {
    pub tabs: Vec<Tab>,
    pub active: String,
    pub on_change: EventHandler<String>,
}

#[component]
pub fn Tabs(props: TabsProps) -> Element {
    rsx! {
        div { class: "tabs",
            for tab in &props.tabs {
                {
                    let key = tab.key.clone();
                    let key_for_class = tab.key.clone();
                    let label = tab.label.clone();
                    let disabled = tab.disabled;
                    let active = props.active.clone();
                    let handler = props.on_change.clone();
                    rsx! {
                        button {
                            class: if active == key_for_class { "tab tab-active" } else { "tab" },
                            r#type: "button",
                            disabled,
                            onclick: move |_| handler.call(key.clone()),
                            "{label}"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_tab_renders_disabled_attribute() {
        fn app() -> Element {
            rsx! {
                Tabs {
                    tabs: vec![
                        Tab { key: "a".to_string(), label: "Open".to_string(), ..Default::default() },
                        Tab { key: "b".to_string(), label: "Locked".to_string(), disabled: true },
                    ],
                    active: "a".to_string(),
                    on_change: |_: String| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("disabled"),
            "disabled attribute missing: {html}"
        );
    }
}
