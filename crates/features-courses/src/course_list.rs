// crates/features-courses/src/course_list.rs
use design_system::{Badge, BadgeTone, Button, ButtonVariant, Card, EmptyState};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct CourseListItem {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub description: Option<String>,
    pub owner_user_id: String,
    pub cover_asset_id: Option<String>,
}

#[derive(Props, Clone, PartialEq)]
pub struct CourseListProps {
    pub courses: Vec<CourseListItem>,
    pub can_create: bool,
    pub on_create_clicked: EventHandler<()>,
}

#[component]
pub fn CourseList(props: CourseListProps) -> Element {
    let mut filter = use_signal(|| String::from("all"));
    let visible: Vec<CourseListItem> = props
        .courses
        .iter()
        .filter(|c| match filter.read().as_str() {
            "all" => true,
            x => c.status == x,
        })
        .cloned()
        .collect();

    let create_h = props.on_create_clicked.clone();
    rsx! {
        div { class: "course-list-page motion-page",
            header { class: "page-header",
                h1 { "Courses" }
                if props.can_create {
                    Button {
                        label: "New Course".to_string(),
                        variant: ButtonVariant::Primary,
                        on_click: move |_| create_h.call(()),
                    }
                }
            }
            div { class: "filter-chips",
                for chip in &["all", "draft", "published", "archived"] {
                    {
                        let me = (*chip).to_string();
                        let active = *filter.read() == me;
                        let me_for_click = me.clone();
                        rsx! {
                            button {
                                class: if active { "chip chip-active" } else { "chip" },
                                onclick: move |_| filter.set(me_for_click.clone()),
                                "{me}"
                            }
                        }
                    }
                }
            }
            if visible.is_empty() {
                EmptyState {
                    title: "No courses".to_string(),
                    description: "There aren't any courses matching this filter yet.".to_string(),
                    cta: None,
                }
            } else {
                div { class: "course-cards",
                    for course in &visible {
                        Card {
                            if let Some(asset_id) = &course.cover_asset_id {
                                crate::file_asset_image::FileAssetImage {
                                    asset_id: asset_id.clone(),
                                    alt: course.title.clone(),
                                    class: Some("course-card-cover".to_string()),
                                }
                            } else {
                                div { class: "course-card-cover-empty course-card-art" }
                            }
                            h3 { a { href: "/courses/{course.slug}", "{course.title}" } }
                            div { class: "card-row",
                                Badge {
                                    label: course.status.clone(),
                                    tone: match course.status.as_str() {
                                        "draft" => BadgeTone::Neutral,
                                        "published" => BadgeTone::Success,
                                        "archived" => BadgeTone::Warning,
                                        _ => BadgeTone::Neutral,
                                    },
                                }
                            }
                            if let Some(desc) = &course.description {
                                p { class: "course-desc", "{desc}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod ssr_tests {
    use super::*;
    use dioxus::prelude::*;

    #[test]
    fn create_button_hidden_when_not_allowed() {
        fn app() -> Element {
            rsx! {
                CourseList {
                    courses: vec![],
                    can_create: false,
                    on_create_clicked: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        let _ = vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(!html.contains("New Course"));
    }
}
