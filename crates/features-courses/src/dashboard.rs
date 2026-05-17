// crates/features-courses/src/dashboard.rs
use design_system::{
    Card, CardVariant, EmptyState, EmptyStateVariant, PageHeader, PageHeaderVariant,
};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct EnrolledCourse {
    pub course_id: String,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub role: String,
    pub next_session_at: Option<String>,
}

#[derive(Props, Clone, PartialEq)]
pub struct DashboardProps {
    pub display_name: String,
    pub courses: Vec<EnrolledCourse>,
    pub upcoming_count: usize,
}

#[component]
pub fn Dashboard(props: DashboardProps) -> Element {
    rsx! {
        div { class: "dashboard page-stack motion-page",
            PageHeader {
                kicker: "Command center".to_string(),
                title: format!("Welcome back, {}", props.display_name),
                subtitle: "Courses, live sessions, assignments, and academy activity in one view.".to_string(),
                variant: PageHeaderVariant::Hero,
            }
            div { class: "dashboard-stats",
                div { class: "dashboard-stat",
                    span { class: "dashboard-stat-label", "Courses" }
                    strong { "{props.courses.len()}" }
                }
                div { class: "dashboard-stat",
                    span { class: "dashboard-stat-label", "Upcoming" }
                    strong { "{props.upcoming_count}" }
                }
            }
            div { class: "dashboard-grid",
                Card {
                    variant: CardVariant::Default,
                    div { class: "card-header",
                        h2 { "Your Courses" }
                    }
                    if props.courses.is_empty() {
                        EmptyState {
                            title: "No courses yet".to_string(),
                            description: "Create one or redeem an enrollment code to get started.".to_string(),
                            variant: EmptyStateVariant::Accent,
                            cta: None,
                        }
                    } else {
                        ul { class: "course-list-mini",
                            for course in &props.courses {
                                {
                                    let slug = course.slug.clone();
                                    let title = course.title.clone();
                                    let role = course.role.clone();
                                    let next = course.next_session_at.clone();
                                    rsx! {
                                        li { class: "course-index-row",
                                            a { href: "/courses/{slug}", "{title}" }
                                            span { class: "role-badge", "{role}" }
                                            if let Some(n) = next {
                                                span { class: "next-session", "next: {n}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Card {
                    variant: CardVariant::Default,
                    div { class: "card-header",
                        h2 { "Upcoming" }
                    }
                    p { class: "dashboard-copy", "{props.upcoming_count} session(s) in the next 30 days." }
                    a { class: "primary-link", href: "/schedule", "View full schedule" }
                }
            }
        }
    }
}

#[cfg(test)]
mod ssr_tests {
    use super::*;

    #[test]
    fn empty_state_renders_when_no_courses() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Eve".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("No courses yet"));
        assert!(
            html.contains("empty-state--accent"),
            "accent empty-state class missing: {html}"
        );
    }

    #[test]
    fn courses_list_renders() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: vec![EnrolledCourse {
                        course_id: "abc".into(),
                        slug: "calc-1".into(),
                        title: "Calc 1".into(),
                        status: "draft".into(),
                        role: "teacher".into(),
                        next_session_at: Some("Tue 5:00 PM".into()),
                    }],
                    upcoming_count: 1usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Calc 1"));
        assert!(html.contains("/courses/calc-1"));
    }

    #[test]
    fn hero_page_header_renders_kicker_and_title() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-page-header--hero"),
            "hero variant class missing: {html}"
        );
        assert!(html.contains("Command center"), "kicker missing: {html}");
        assert!(html.contains("Welcome back, Tee"), "title missing: {html}");
    }
}
