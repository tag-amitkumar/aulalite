// crates/design-system/src/tabs.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct Tab {
    pub key: String,
    pub label: String,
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
                    let active = props.active.clone();
                    let handler = props.on_change.clone();
                    rsx! {
                        button {
                            class: if active == key_for_class { "tab tab-active" } else { "tab" },
                            onclick: move |_| handler.call(key.clone()),
                            "{label}"
                        }
                    }
                }
            }
        }
    }
}
