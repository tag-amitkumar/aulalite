// crates/design-system/src/badge.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub enum BadgeTone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Props, Clone, PartialEq)]
pub struct BadgeProps {
    pub label: String,
    #[props(default = BadgeTone::Neutral)]
    pub tone: BadgeTone,
}

#[component]
pub fn Badge(props: BadgeProps) -> Element {
    let class = match props.tone {
        BadgeTone::Neutral => "badge badge-neutral",
        BadgeTone::Info => "badge badge-info",
        BadgeTone::Success => "badge badge-success",
        BadgeTone::Warning => "badge badge-warning",
        BadgeTone::Danger => "badge badge-danger",
    };
    rsx! { span { class: "{class}", "{props.label}" } }
}
