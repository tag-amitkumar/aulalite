// crates/features-courses/src/course_detail.rs
use design_system::{Badge, BadgeTone, Tab, Tabs};
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct CourseDetailProps {
    pub course_title: String,
    pub course_status: String,
    pub can_admin: bool,
    pub active_tab: String,
    pub on_tab_change: EventHandler<String>,
    pub children: Element,
}

#[component]
pub fn CourseDetail(props: CourseDetailProps) -> Element {
    let mut tabs: Vec<Tab> = vec![
        Tab { key: "outline".to_string(), label: "Outline".to_string() },
        Tab { key: "schedule".to_string(), label: "Schedule".to_string() },
    ];
    if props.can_admin {
        tabs.push(Tab { key: "people".to_string(), label: "People".to_string() });
        tabs.push(Tab { key: "edit".to_string(), label: "Edit".to_string() });
    }
    let on_change = props.on_tab_change.clone();

    rsx! {
        div { class: "course-detail",
            header { class: "course-detail-header",
                h1 { "{props.course_title}" }
                Badge {
                    label: props.course_status.clone(),
                    tone: match props.course_status.as_str() {
                        "draft" => BadgeTone::Neutral,
                        "published" => BadgeTone::Success,
                        "archived" => BadgeTone::Warning,
                        _ => BadgeTone::Neutral,
                    },
                }
            }
            Tabs { tabs: tabs, active: props.active_tab.clone(),
                on_change: move |k| on_change.call(k) }
            div { class: "course-detail-body", {props.children} }
        }
    }
}
