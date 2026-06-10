// crates/features-courses/src/dashboard.rs
use design_system::kinetics_ui::{MetricCard, MetricTone};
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
    /// When true, render the "Finish setting up your workspace" onboarding CTA
    /// above the dashboard. The route sets this only for an org-admin who has
    /// zero courses, so it disappears on its own once a course exists — no
    /// backend "onboarded" flag needed.
    #[props(default)]
    pub show_setup_banner: bool,
}

/// The onboarding CTA banner shown above the dashboard for an org-admin with no
/// courses yet. Links to `/onboarding`. Pure so it's SSR-testable.
fn setup_banner() -> Element {
    rsx! {
        Card {
            variant: CardVariant::Default,
            div { class: "onboarding-banner",
                div { class: "onboarding-banner-copy",
                    h2 { class: "onboarding-banner-title", "Finish setting up your workspace" }
                    p { class: "muted",
                        "Name your workspace, pick a brand color, invite teachers, and create your first course."
                    }
                }
                a { class: "primary-link onboarding-banner-cta", href: "/onboarding",
                    "Set up your workspace"
                }
            }
        }
    }
}

#[component]
pub fn Dashboard(props: DashboardProps) -> Element {
    rsx! {
        div { class: "dashboard page-stack motion-page",
            if props.show_setup_banner {
                {setup_banner()}
            }
            PageHeader {
                kicker: "Command center".to_string(),
                title: format!("Welcome back, {}", props.display_name),
                subtitle: "Courses, live sessions, assignments, and academy activity in one view.".to_string(),
                variant: PageHeaderVariant::Hero,
            }
            // KPI strip — kinetics MetricCard tiles (glass/elevation styling
            // inherits AulaLite's brand via the design_system token bridge).
            // Layout lives on .dashboard-metrics in components.css (Cycle 7
            // polish) so the strip participates in the .page-stack rhythm.
            div {
                class: "dashboard-metrics",
                MetricCard {
                    label: "Courses".to_string(),
                    value: props.courses.len().to_string(),
                    tone: MetricTone::Info,
                }
                MetricCard {
                    label: "Upcoming sessions".to_string(),
                    value: props.upcoming_count.to_string(),
                    tone: if props.upcoming_count > 0 { MetricTone::Success } else { MetricTone::Neutral },
                }
                MetricCard {
                    label: "Teaching".to_string(),
                    value: props
                        .courses
                        .iter()
                        .filter(|c| c.role == "teacher")
                        .count()
                        .to_string(),
                    tone: MetricTone::Neutral,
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

    #[test]
    fn setup_banner_renders_when_flagged_and_zero_courses() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Admin".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                    show_setup_banner: true,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Finish setting up your workspace"),
            "setup banner missing: {html}"
        );
        assert!(html.contains("/onboarding"), "onboarding link missing: {html}");
        assert!(html.contains("onboarding-banner"));
    }

    #[test]
    fn setup_banner_absent_when_not_flagged() {
        // A non-admin (or admin with courses) never sets the flag → no banner.
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: vec![EnrolledCourse {
                        course_id: "abc".into(),
                        slug: "calc-1".into(),
                        title: "Calc 1".into(),
                        status: "published".into(),
                        role: "teacher".into(),
                        next_session_at: None,
                    }],
                    upcoming_count: 0usize,
                    show_setup_banner: false,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains("Finish setting up your workspace"),
            "setup banner leaked: {html}"
        );
        assert!(!html.contains("/onboarding"), "onboarding link leaked: {html}");
    }

    #[test]
    fn dashboard_renders_kinetics_metric_cards() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: vec![EnrolledCourse {
                        course_id: "abc".into(),
                        slug: "calc-1".into(),
                        title: "Calc 1".into(),
                        status: "published".into(),
                        role: "teacher".into(),
                        next_session_at: None,
                    }],
                    upcoming_count: 2usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        // The kinetics MetricCard renders with its `.ui-metric-card` class
        // (styled via the design_system token bridge → AulaLite brand) and
        // carries our KPI labels — proving the library is wired end-to-end.
        assert!(
            html.contains("ui-metric-card"),
            "kinetics metric-card class missing: {html}"
        );
        assert!(
            html.contains("Upcoming sessions"),
            "metric label missing: {html}"
        );
        assert!(html.contains("Teaching"), "teaching metric missing: {html}");
    }
}
