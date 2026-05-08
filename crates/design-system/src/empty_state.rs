// crates/design-system/src/empty_state.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct EmptyStateProps {
    pub title: String,
    pub description: String,
    #[props(default)]
    pub cta: Option<Element>,
}

#[component]
pub fn EmptyState(props: EmptyStateProps) -> Element {
    rsx! {
        div { class: "empty-state",
            h3 { class: "empty-state-title", "{props.title}" }
            p { class: "empty-state-desc", "{props.description}" }
            if let Some(cta) = &props.cta {
                div { class: "empty-state-cta", {cta} }
            }
        }
    }
}
