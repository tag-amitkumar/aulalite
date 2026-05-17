// crates/design-system/src/badge.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq, Default)]
pub enum BadgeTone {
    #[default]
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
    Live,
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
        BadgeTone::Live => "badge badge-live",
    };
    rsx! { span { class: "{class}", "{props.label}" } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_live_tone_renders_class() {
        fn app() -> Element {
            rsx! {
                Badge {
                    label: "LIVE".to_string(),
                    tone: BadgeTone::Live,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("badge-live"),
            "badge-live class missing: {html}"
        );
    }
}
