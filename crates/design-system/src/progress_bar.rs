// crates/design-system/src/progress_bar.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ProgressBarProps {
    /// 0.0..=1.0
    pub value: f32,
    #[props(default)]
    pub label: Option<String>,
}

#[component]
pub fn ProgressBar(props: ProgressBarProps) -> Element {
    let pct = (props.value.clamp(0.0, 1.0) * 100.0).round() as i32;
    rsx! {
        div { class: "ds-progress",
            div { class: "ds-progress-fill", style: "width: {pct}%" }
            if let Some(label) = &props.label {
                span { class: "ds-progress-label", "{label}" }
            } else {
                span { class: "ds-progress-label", "{pct}%" }
            }
        }
    }
}
