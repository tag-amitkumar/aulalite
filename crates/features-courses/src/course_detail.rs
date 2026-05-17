// crates/features-courses/src/course_detail.rs
use crate::file_asset_image::FileAssetImage;
use design_system::{
    Badge, BadgeTone, Button, ButtonVariant, PageHeader, PageHeaderVariant, Tab, Tabs,
};
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct CourseDetailProps {
    pub course_title: String,
    pub course_status: String,
    pub course_cover_asset_id: Option<String>,
    pub can_admin: bool,
    pub active_tab: String,
    pub on_tab_change: EventHandler<String>,
    pub children: Element,
}

#[component]
pub fn CourseDetail(props: CourseDetailProps) -> Element {
    let mut tabs: Vec<Tab> = vec![
        Tab {
            key: "outline".to_string(),
            label: "Outline".to_string(),
            disabled: false,
        },
        Tab {
            key: "assignments".to_string(),
            label: "Assignments".to_string(),
            disabled: false,
        },
        Tab {
            key: "schedule".to_string(),
            label: "Schedule".to_string(),
            disabled: false,
        },
    ];
    if props.can_admin {
        tabs.push(Tab {
            key: "people".to_string(),
            label: "People".to_string(),
            disabled: false,
        });
        tabs.push(Tab {
            key: "edit".to_string(),
            label: "Edit".to_string(),
            disabled: false,
        });
    }
    let on_change = props.on_tab_change.clone();

    let status_tone = match props.course_status.as_str() {
        "draft" => BadgeTone::Neutral,
        "published" => BadgeTone::Success,
        "archived" => BadgeTone::Warning,
        _ => BadgeTone::Neutral,
    };
    let status_label = props.course_status.clone();
    let actions: Option<Element> = if props.can_admin {
        let on_change_edit = props.on_tab_change.clone();
        Some(rsx! {
            Badge { label: status_label, tone: status_tone }
            Button {
                label: "Edit".to_string(),
                variant: ButtonVariant::Ghost,
                button_type: "button".to_string(),
                on_click: move |_| on_change_edit.call("edit".to_string()),
            }
        })
    } else {
        Some(rsx! {
            Badge { label: status_label, tone: status_tone }
        })
    };

    rsx! {
        div { class: "course-detail motion-page",
            if let Some(asset_id) = &props.course_cover_asset_id {
                div { class: "course-detail-banner",
                    FileAssetImage {
                        asset_id: asset_id.clone(),
                        alt: props.course_title.clone(),
                        class: Some("course-banner-img".to_string()),
                    }
                }
            }
            PageHeader {
                kicker: "Course".to_string(),
                title: props.course_title.clone(),
                variant: PageHeaderVariant::Hero,
                actions: actions,
            }
            Tabs { tabs: tabs, active: props.active_tab.clone(),
                on_change: move |k| on_change.call(k) }
            div { class: "course-detail-body", {props.children} }
        }
    }
}
