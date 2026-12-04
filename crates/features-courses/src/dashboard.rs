// crates/features-courses/src/dashboard.rs
use crate::class_time::{class_time_sort_key, day_part, format_class_time_range, ClassTimeEditor};
use crate::schedule_view::format_session_ts;
use core_types::TenantRole;
use design_system::kinetics_ui::{MetricCard, MetricTone};
use design_system::{
    Card, CardVariant, EmptyState, EmptyStateVariant, PageHeader, PageHeaderVariant,
};
use dioxus::prelude::*;

/// Tasteful on-brand hero accent: a faint orbital motif + a gold "live" play
/// glyph, echoing the auth hero / generated course covers. Self-contained inline
/// SVG (no external text → no injection surface); strokes use `currentColor` so
/// it recolors for light + dark, with the gold (#b08842) brand accent inline.
const DASHBOARD_HERO_SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' \
viewBox='0 0 220 160' fill='none' role='img' aria-hidden='true' width='100%' \
height='100%' preserveAspectRatio='xMidYMid meet'>\
<g stroke='currentColor' stroke-opacity='0.14' stroke-width='1.5'>\
<circle cx='150' cy='66' r='86'/><circle cx='150' cy='66' r='58'/>\
<circle cx='150' cy='66' r='30'/></g>\
<circle cx='150' cy='66' r='30' fill='#b08842' fill-opacity='0.12' \
stroke='#b08842' stroke-width='2'/>\
<path d='M143 53 L166 66 L143 79 Z' fill='#b08842'/>\
<g stroke='currentColor' stroke-opacity='0.28' stroke-width='3' \
stroke-linecap='round'>\
<line x1='24' y1='52' x2='84' y2='52'/><line x1='24' y1='72' x2='104' y2='72'/>\
<line x1='24' y1='92' x2='72' y2='92'/></g>\
<line x1='24' y1='52' x2='60' y2='52' stroke='#b08842' stroke-width='3' \
stroke-linecap='round'/></svg>";

#[derive(Clone, PartialEq)]
pub struct EnrolledCourse {
    pub course_id: String,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub role: String,
    pub next_session_at: Option<String>,
    /// The course subject, shown before the status when set.
    pub subject_name: Option<String>,
    /// Regular class time "HH:MM" (24h); None when the course has none.
    pub class_start_time: Option<String>,
    pub class_end_time: Option<String>,
}

/// One row in the "Coming up" list.
#[derive(Clone, PartialEq)]
pub struct UpcomingSession {
    pub session_id: String,
    pub course_title: String,
    pub title: String,
    /// Backend timestamp; humanized with [`format_session_ts`].
    pub starts_at: String,
    pub duration_minutes: i32,
    pub status: String,
}

/// Range choices offered on the "Coming up" card, in days.
pub const UPCOMING_RANGES: [u32; 3] = [7, 30, 90];
/// How many sessions the card lists before linking to the full schedule.
const UPCOMING_LIST_LIMIT: usize = 6;

/// "Nov 5 – Dec 5, 2026" (or "Dec 20, 2026 – Jan 19, 2027" across a year).
pub fn format_date_range(start: chrono::NaiveDate, days: u32) -> String {
    let end = start + chrono::Duration::days(i64::from(days));
    if start.format("%Y").to_string() == end.format("%Y").to_string() {
        format!("{} – {}", start.format("%b %-d"), end.format("%b %-d, %Y"))
    } else {
        format!(
            "{} – {}",
            start.format("%b %-d, %Y"),
            end.format("%b %-d, %Y")
        )
    }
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
    /// The tenant-level role shapes language and next actions. Course-level
    /// roles still appear on individual course rows.
    #[props(default)]
    pub tenant_role: Option<TenantRole>,
    #[props(default)]
    pub is_platform_admin: bool,
    /// Role panel shown right below the hero (organization summary for
    /// organization admins, profile card for students).
    #[props(default)]
    pub overview: Option<Element>,
    /// Sessions inside the selected range, soonest first.
    #[props(default)]
    pub upcoming: Vec<UpcomingSession>,
    /// Selected "Coming up" window in days.
    #[props(default = 30)]
    pub range_days: u32,
    /// The viewer's local date, used to print the real date range.
    #[props(default)]
    pub today: Option<chrono::NaiveDate>,
    /// Fired when the viewer picks another range.
    #[props(default)]
    pub on_range_change: Option<EventHandler<u32>>,
    /// Fired with (course_id, Some((start, end)) | None) to set/clear a class
    /// time. When absent, tiles don't offer "Change time".
    #[props(default)]
    pub on_change_time: Option<EventHandler<(String, Option<(String, String)>)>>,
    /// Course id whose class time is currently being saved.
    #[props(default)]
    pub saving_time_for: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DashboardAudience {
    Owner,
    Administrator,
    Teacher,
    TeachingAssistant,
    Learner,
    Parent,
}

fn dashboard_audience(role: Option<TenantRole>, is_platform_admin: bool) -> DashboardAudience {
    if matches!(role, Some(TenantRole::OrgOwner)) {
        return DashboardAudience::Owner;
    }
    if is_platform_admin || matches!(role, Some(TenantRole::OrgAdmin)) {
        return DashboardAudience::Administrator;
    }
    match role {
        Some(TenantRole::Teacher) => DashboardAudience::Teacher,
        Some(TenantRole::Ta) => DashboardAudience::TeachingAssistant,
        Some(TenantRole::Parent) => DashboardAudience::Parent,
        _ => DashboardAudience::Learner,
    }
}

fn course_role_label(role: &str) -> &str {
    match role {
        "teacher" => "Teaching",
        "ta" => "Teaching assistant",
        "student" => "Learning",
        _ => "Member",
    }
}

fn status_label(status: &str) -> &str {
    match status {
        "draft" => "Draft",
        "published" => "Published",
        "unpublished" => "Unpublished",
        "archived" => "Archived",
        _ => "Course",
    }
}

/// The onboarding CTA banner shown above the dashboard for an org-admin with no
/// courses yet. Links to `/onboarding`. Pure so it's SSR-testable.
fn setup_banner() -> Element {
    rsx! {
        Card {
            variant: CardVariant::Premium,
            div { class: "onboarding-banner",
                div { class: "onboarding-banner-signal", "aria-hidden": "true",
                    span { "01" }
                }
                div { class: "onboarding-banner-copy",
                    p { class: "onboarding-banner-eyebrow", "2-minute guided setup" }
                    h2 { class: "onboarding-banner-title", "Turn your workspace into an academy" }
                    p { class: "muted", "Add your brand, invite your teaching team, and create the first course." }
                    ul { class: "onboarding-banner-checks", "aria-label": "Setup includes",
                        li { "Brand" }
                        li { "Team" }
                        li { "Course" }
                    }
                }
                a { class: "primary-link onboarding-banner-cta", href: "/onboarding",
                    "Continue setup"
                }
            }
        }
    }
}

#[component]
pub fn Dashboard(props: DashboardProps) -> Element {
    // Courses where this user teaches. Pure students always have zero, and a
    // "Teaching 0" tile reads as authoring vocabulary on a student surface —
    // so the Teaching metric only renders when the user actually teaches.
    let teaching_count = props
        .courses
        .iter()
        .filter(|c| matches!(c.role.as_str(), "teacher" | "ta"))
        .count();
    let audience = dashboard_audience(props.tenant_role, props.is_platform_admin);
    let (
        kicker,
        subtitle,
        courses_label,
        sessions_label,
        empty_title,
        empty_description,
        empty_cta_href,
        empty_cta_label,
        no_sessions_copy,
    ) = match audience {
        DashboardAudience::Owner => (
            "Owner command center",
            "Lead your academy at a glance, then jump into teaching, team, and commercial operations.",
            "Academy courses",
            "Upcoming sessions",
            "Build your first learning space",
            "Start with a course, then add lessons and schedule the first live session.",
            "/courses/new",
            "Create a course",
            "Your next live session will appear here as soon as it is scheduled.",
        ),
        DashboardAudience::Administrator => (
            "Academy operations",
            "Run the teaching team, courses, and day-to-day workspace experience from one focused view.",
            "Academy courses",
            "Upcoming sessions",
            "Build your first learning space",
            "Start with a course, then add lessons and schedule the first live session.",
            "/courses/new",
            "Create a course",
            "Your next live session will appear here as soon as it is scheduled.",
        ),
        DashboardAudience::Teacher => (
            "Teaching studio",
            "Your courses, live sessions, and teaching priorities are ready in one focused workspace.",
            "Teaching courses",
            "Upcoming sessions",
            "Create your first course",
            "Set up a course shell, add the outline, and invite learners when you are ready.",
            "/courses/new",
            "Create a course",
            "Plan your next live session from one of your teaching courses.",
        ),
        DashboardAudience::TeachingAssistant => (
            "Teaching workspace",
            "Stay close to the courses you support, upcoming sessions, and learner activity.",
            "Supported courses",
            "Upcoming sessions",
            "No assigned courses yet",
            "Once an academy owner or teacher adds you to a course, it will appear here.",
            "/schedule",
            "View schedule",
            "Assigned live sessions will appear here when your teaching team schedules them.",
        ),
        DashboardAudience::Learner => (
            "Learning home",
            "Pick up where you left off, see what is live next, and keep your learning momentum moving.",
            "Enrolled courses",
            "Upcoming live classes",
            "Your next course starts here",
            "Join with an enrollment code from your academy to unlock lessons and live classes.",
            "/redeem",
            "Join a course",
            "New live classes will appear here when your teachers schedule them.",
        ),
        DashboardAudience::Parent => (
            "Family overview",
            "See the learning spaces connected to your family and keep upcoming activity in view.",
            "Linked courses",
            "Upcoming sessions",
            "No learner activity linked yet",
            "Open the family view to connect a learner invitation and follow their progress.",
            "/parent",
            "Open family view",
            "Upcoming learner sessions will appear here once a learner is connected.",
        ),
    };
    let can_manage_all = matches!(
        audience,
        DashboardAudience::Owner | DashboardAudience::Administrator
    );
    let mut editing_time: Signal<Option<String>> = use_signal(|| None);
    let mut courses_sorted = props.courses.clone();
    // Morning → evening; courses without a class time go last, then by title.
    courses_sorted.sort_by(|a, b| {
        class_time_sort_key(a.class_start_time.as_deref())
            .cmp(&class_time_sort_key(b.class_start_time.as_deref()))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    let range_days = props.range_days;
    let range_label = props.today.map(|d| format_date_range(d, range_days));
    let on_range_change = props.on_range_change;
    let upcoming_shown: Vec<UpcomingSession> = props
        .upcoming
        .iter()
        .take(UPCOMING_LIST_LIMIT)
        .cloned()
        .collect();
    let upcoming_more = props.upcoming.len().saturating_sub(UPCOMING_LIST_LIMIT);
    let session_noun = match (audience, props.upcoming_count) {
        (DashboardAudience::Learner, 1) => "live class",
        (DashboardAudience::Learner, _) => "live classes",
        (_, 1) => "session",
        _ => "sessions",
    };
    let hero_actions = match audience {
        DashboardAudience::Owner => rsx! {
            a { class: "ds-button ds-button--primary", href: "/courses/new", "Create course" }
            a { class: "ds-button ds-button--secondary", href: "/admin/billing", "Plan & billing" }
        },
        DashboardAudience::Administrator => rsx! {
            a { class: "ds-button ds-button--primary", href: "/courses/new", "Create course" }
            a { class: "ds-button ds-button--secondary", href: "/admin", "Manage academy" }
        },
        DashboardAudience::Teacher => rsx! {
            a { class: "ds-button ds-button--primary", href: "/courses/new", "Create course" }
            a { class: "ds-button ds-button--secondary", href: "/schedule", "Teaching schedule" }
        },
        DashboardAudience::TeachingAssistant => rsx! {
            a { class: "ds-button ds-button--primary", href: "/courses", "Open teaching workspace" }
            a { class: "ds-button ds-button--secondary", href: "/schedule", "Teaching schedule" }
        },
        DashboardAudience::Learner => rsx! {
            a { class: "ds-button ds-button--primary", href: "/redeem", "Join a course" }
            a { class: "ds-button ds-button--secondary", href: "/schedule", "My schedule" }
        },
        DashboardAudience::Parent => rsx! {
            a { class: "ds-button ds-button--primary", href: "/parent", "Open family view" }
        },
    };
    let empty_cta = rsx! {
        a { class: "ds-button ds-button--primary", href: "{empty_cta_href}", "{empty_cta_label}" }
    };
    rsx! {
        div { class: "dashboard page-stack motion-page",
            if props.show_setup_banner {
                {setup_banner()}
            }
            // The hero PageHeader was text-only and the .dashboard-hero CSS
            // (gold-wash overlay) was orphaned — nothing carried the class. Wrap
            // it in .dashboard-hero so the styled hero actually renders, with a
            // tasteful on-brand inline-SVG "live academy" accent on the side.
            header { class: "dashboard-hero",
                div { class: "dashboard-hero-body",
                    PageHeader {
                        kicker: kicker.to_string(),
                        title: if props.display_name.trim().is_empty() {
                            "Welcome back".to_string()
                        } else {
                            format!("Welcome back, {}", props.display_name)
                        },
                        subtitle: subtitle.to_string(),
                        variant: PageHeaderVariant::Hero,
                    }
                    nav { class: "dashboard-hero-actions", "aria-label": "Recommended actions",
                        {hero_actions}
                    }
                }
                div {
                    class: "dashboard-hero-art",
                    "aria-hidden": "true",
                    dangerous_inner_html: DASHBOARD_HERO_SVG,
                }
            }
            if let Some(overview) = props.overview.clone() {
                {overview}
            }
            // KPI strip — kinetics MetricCard tiles (glass/elevation styling
            // inherits AulaLite's brand via the design_system token bridge).
            // Layout lives on .dashboard-metrics in components.css (Cycle 7
            // polish) so the strip participates in the .page-stack rhythm.
            div {
                class: "dashboard-metrics",
                MetricCard {
                    label: courses_label.to_string(),
                    value: props.courses.len().to_string(),
                    tone: MetricTone::Info,
                }
                MetricCard {
                    label: sessions_label.to_string(),
                    value: props.upcoming_count.to_string(),
                    tone: if props.upcoming_count > 0 { MetricTone::Success } else { MetricTone::Neutral },
                }
                if teaching_count > 0 {
                    MetricCard {
                        label: "Teaching".to_string(),
                        value: teaching_count.to_string(),
                        tone: MetricTone::Neutral,
                    }
                }
            }
            div { class: "dashboard-grid",
                Card {
                    variant: CardVariant::Default,
                    div { class: "card-header dashboard-card-header",
                        h2 { "Your courses" }
                        if !props.courses.is_empty() {
                            a { class: "dashboard-card-link", href: "/courses", "View all" }
                        }
                    }
                    if props.courses.is_empty() {
                        EmptyState {
                            title: empty_title.to_string(),
                            description: empty_description.to_string(),
                            variant: EmptyStateVariant::Accent,
                            cta: Some(empty_cta),
                        }
                    } else {
                        // Compact tile grid, morning → evening by class time.
                        // The title link stretches over the tile; the
                        // "Change time" control sits above it.
                        ul { class: "course-tiles",
                            for course in courses_sorted {
                                {
                                    let course_id = course.course_id.clone();
                                    let slug = course.slug.clone();
                                    let title = course.title.clone();
                                    let initial = title
                                        .chars()
                                        .find(|c| c.is_alphanumeric())
                                        .map(|c| c.to_uppercase().to_string())
                                        .unwrap_or_else(|| "•".to_string());
                                    let role = course.role.clone();
                                    let role_label = course_role_label(&role);
                                    let course_status = match course.subject_name.as_deref() {
                                        Some(subject) => format!("{subject} · {}", status_label(&course.status)),
                                        None => status_label(&course.status).to_string(),
                                    };
                                    let status_class = format!(
                                        "course-tile-status course-tile-status--{}",
                                        course.status
                                    );
                                    let time_label = format_class_time_range(
                                        course.class_start_time.as_deref(),
                                        course.class_end_time.as_deref(),
                                    );
                                    let tile_class = match day_part(course.class_start_time.as_deref()) {
                                        Some(part) => format!("course-tile course-tile--{part}"),
                                        None => "course-tile".to_string(),
                                    };
                                    let can_edit = props.on_change_time.is_some()
                                        && (can_manage_all || role == "teacher");
                                    let is_editing =
                                        editing_time.read().as_deref() == Some(course_id.as_str());
                                    let saving =
                                        props.saving_time_for.as_deref() == Some(course_id.as_str());
                                    let on_change_time = props.on_change_time;
                                    let id_for_open = course_id.clone();
                                    let id_for_save = course_id.clone();
                                    // Humanize the raw backend timestamp (falls back to
                                    // the raw string if it isn't parseable).
                                    let next = course
                                        .next_session_at
                                        .as_deref()
                                        .map(format_session_ts);
                                    rsx! {
                                        li { class: "{tile_class}", key: "{course_id}",
                                            div { class: "course-tile-top",
                                                span { class: "course-tile-initial", "aria-hidden": "true", "{initial}" }
                                                if let Some(t) = &time_label {
                                                    span { class: "course-tile-time", "{t}" }
                                                } else {
                                                    span { class: "course-tile-time course-tile-time--unset", "No class time" }
                                                }
                                            }
                                            a { class: "course-tile-link", href: "/courses/{slug}", title: "{title}",
                                                span { class: "course-tile-title", "{title}" }
                                            }
                                            span { class: "course-tile-meta",
                                                span { class: "{status_class}", "{course_status}" }
                                                span { class: "role-badge", "{role_label}" }
                                            }
                                            if let Some(n) = next {
                                                span { class: "next-session", "Next: {n}" }
                                            }
                                            if can_edit && !is_editing {
                                                button {
                                                    r#type: "button",
                                                    class: "course-tile-time-button",
                                                    "aria-label": "Change class time for {title}",
                                                    onclick: move |_| editing_time.set(Some(id_for_open.clone())),
                                                    if time_label.is_some() { "Change time" } else { "Set time" }
                                                }
                                            }
                                            if is_editing {
                                                ClassTimeEditor {
                                                    start: course.class_start_time.clone(),
                                                    end: course.class_end_time.clone(),
                                                    saving,
                                                    compact: true,
                                                    on_save: move |value: Option<(String, String)>| {
                                                        if let Some(h) = on_change_time {
                                                            h.call((id_for_save.clone(), value));
                                                        }
                                                        editing_time.set(None);
                                                    },
                                                    on_cancel: move |_| editing_time.set(None),
                                                }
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
                    div { class: "card-header dashboard-card-header",
                        h2 { "Coming up" }
                        a { class: "dashboard-card-link", href: "/schedule", "Full schedule" }
                    }
                    div { class: "upcoming-range", role: "group", "aria-label": "Date range",
                        for days in UPCOMING_RANGES {
                            button {
                                r#type: "button",
                                class: if days == range_days { "upcoming-range-option is-active" } else { "upcoming-range-option" },
                                "aria-pressed": if days == range_days { "true" } else { "false" },
                                disabled: on_range_change.is_none(),
                                onclick: move |_| {
                                    if let Some(h) = on_range_change {
                                        h.call(days);
                                    }
                                },
                                "{days} days"
                            }
                        }
                    }
                    if let Some(label) = &range_label {
                        p { class: "upcoming-range-dates", "{label}" }
                    }
                    div { class: "dashboard-upcoming-readout",
                        strong { "{props.upcoming_count}" }
                        span { "{session_noun} in the next {range_days} days" }
                    }
                    if props.upcoming_count == 0 {
                        p { class: "dashboard-upcoming-note", "{no_sessions_copy}" }
                    } else if upcoming_shown.is_empty() {
                        p { class: "dashboard-upcoming-note", "Everything scheduled across your courses, all in one place." }
                    } else {
                        ul { class: "upcoming-list",
                            for session in upcoming_shown {
                                {
                                    let when = format_session_ts(&session.starts_at);
                                    let live = session.status == "live";
                                    rsx! {
                                        li { class: "upcoming-item", key: "{session.session_id}",
                                            div { class: "upcoming-item-when",
                                                "{when}"
                                                if live {
                                                    span { class: "upcoming-item-live", "Live" }
                                                }
                                            }
                                            div { class: "upcoming-item-title", "{session.title}" }
                                            div { class: "upcoming-item-course",
                                                "{session.course_title} · {session.duration_minutes} min"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if upcoming_more > 0 {
                            a { class: "dashboard-card-link upcoming-more", href: "/schedule",
                                "+{upcoming_more} more in this range"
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
        assert!(html.contains("Your next course starts here"));
        assert!(html.contains("/redeem"), "learner CTA missing: {html}");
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
                        subject_name: None,
                        class_start_time: None,
                        class_end_time: None,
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
        // Non-timestamp strings pass through the formatter untouched.
        assert!(html.contains("Next: Tue 5:00 PM"), "fallback lost: {html}");
    }

    #[test]
    fn greeting_without_a_first_name_shows_no_name() {
        // Until the user has told us what to call them, the hero greets them
        // without a name (never with their email address).
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: String::new(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Welcome back"), "{html}");
        assert!(!html.contains("Welcome back,"), "dangling comma: {html}");
    }

    #[test]
    fn overview_renders_between_the_hero_and_the_metrics() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Ola".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                    overview: Some(rsx! { p { "Overview probe" } }),
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        let hero = html.find("Welcome back, Ola").expect("hero");
        let probe = html.find("Overview probe").expect("overview missing");
        let metrics = html.find("dashboard-metrics").expect("metrics");
        assert!(hero < probe && probe < metrics, "{html}");
    }

    #[test]
    fn course_row_shows_subject_with_status() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Sam".to_string(),
                    courses: vec![EnrolledCourse {
                        course_id: "c1".into(),
                        slug: "physics-11".into(),
                        title: "Physics 11".into(),
                        status: "published".into(),
                        role: "student".into(),
                        next_session_at: None,
                        subject_name: Some("Physics".into()),
                        class_start_time: None,
                        class_end_time: None,
                    }],
                    upcoming_count: 0usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Physics 11"), "{html}");
        assert!(html.contains("Physics · Published"), "{html}");
    }

    #[test]
    fn next_session_timestamp_renders_humanized() {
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
                        next_session_at: Some("2026-06-19T22:39:04.5996892".into()),
                        subject_name: None,
                        class_start_time: None,
                        class_end_time: None,
                    }],
                    upcoming_count: 1usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Next: Jun 19, 2026 10:39 PM"),
            "humanized next-session missing: {html}"
        );
        assert!(
            !html.contains("2026-06-19T22:39"),
            "raw ISO timestamp leaked: {html}"
        );
    }

    #[test]
    fn hero_page_header_renders_kicker_and_title() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                    tenant_role: Some(TenantRole::OrgOwner),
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
        // The hero is now wrapped in the (previously orphaned) .dashboard-hero
        // surface with an on-brand inline-SVG accent.
        assert!(
            html.contains("dashboard-hero"),
            "dashboard-hero wrapper missing: {html}"
        );
        assert!(
            html.contains("dashboard-hero-art"),
            "dashboard-hero artwork slot missing: {html}"
        );
        assert!(html.contains("<svg"), "hero accent svg missing: {html}");
        assert!(
            html.contains("Owner command center"),
            "kicker missing: {html}"
        );
        assert!(
            html.contains("Create course"),
            "owner action missing: {html}"
        );
        assert!(
            html.contains("Plan &#38; billing")
                || html.contains("Plan &amp; billing")
                || html.contains("Plan & billing"),
            "owner action missing: {html}"
        );
        assert!(html.contains("Welcome back, Tee"), "title missing: {html}");
    }

    fn timed(id: &str, title: &str, start: Option<&str>, end: Option<&str>) -> EnrolledCourse {
        EnrolledCourse {
            course_id: id.into(),
            slug: id.into(),
            title: title.into(),
            status: "published".into(),
            role: "teacher".into(),
            next_session_at: None,
            subject_name: None,
            class_start_time: start.map(Into::into),
            class_end_time: end.map(Into::into),
        }
    }

    #[test]
    fn tiles_show_class_time_and_sort_morning_to_evening() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: vec![
                        timed("eve", "Evening Yoga", Some("18:00"), Some("19:00")),
                        timed("none", "Anytime Reading", None, None),
                        timed("am", "Morning Math", Some("08:30"), Some("09:45")),
                        timed("noon", "Lunch Lab", Some("11:30"), Some("13:00")),
                    ],
                    upcoming_count: 0usize,
                    tenant_role: Some(TenantRole::Teacher),
                    on_change_time: move |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("8:30 – 9:45 AM"), "{html}");
        assert!(html.contains("11:30 AM – 1:00 PM"), "{html}");
        assert!(html.contains("6:00 – 7:00 PM"), "{html}");
        assert!(html.contains("No class time"), "{html}");
        let pos = |t: &str| {
            html.find(t)
                .unwrap_or_else(|| panic!("{t} missing: {html}"))
        };
        assert!(pos("Morning Math") < pos("Lunch Lab"));
        assert!(pos("Lunch Lab") < pos("Evening Yoga"));
        assert!(pos("Evening Yoga") < pos("Anytime Reading"));
        assert!(html.contains("course-tile--morning"), "{html}");
        assert!(html.contains("Change time"), "{html}");
        assert!(html.contains("Set time"), "{html}");
    }

    #[test]
    fn change_time_hidden_for_students_and_without_handler() {
        fn student() -> Element {
            let mut c = timed("a", "Calc", Some("09:00"), Some("10:00"));
            c.role = "student".into();
            rsx! {
                Dashboard {
                    display_name: "Stu".to_string(),
                    courses: vec![c],
                    upcoming_count: 0usize,
                    on_change_time: move |_| {},
                }
            }
        }
        fn no_handler() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: vec![timed("a", "Calc", Some("09:00"), Some("10:00"))],
                    upcoming_count: 0usize,
                    tenant_role: Some(TenantRole::Teacher),
                }
            }
        }
        for app in [student as fn() -> Element, no_handler] {
            let mut vdom = VirtualDom::new(app);
            vdom.rebuild_in_place();
            let html = dioxus_ssr::render(&vdom);
            assert!(html.contains("9:00 – 10:00 AM"), "{html}");
            assert!(!html.contains("Change time"), "{html}");
        }
    }

    #[test]
    fn date_range_label_spans_months_and_years() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        assert_eq!(format_date_range(d, 30), "Nov 5 – Dec 5, 2026");
        assert_eq!(format_date_range(d, 7), "Nov 5 – Nov 12, 2026");
        assert_eq!(format_date_range(d, 90), "Nov 5, 2026 – Feb 3, 2027");
    }

    #[test]
    fn coming_up_lists_sessions_with_range_and_dates() {
        fn app() -> Element {
            let upcoming: Vec<UpcomingSession> = (0..8)
                .map(|i| UpcomingSession {
                    session_id: format!("s{i}"),
                    course_title: "Calc 1".into(),
                    title: format!("Lecture {i}"),
                    starts_at: format!("2026-11-{:02}T15:00:00Z", 6 + i),
                    duration_minutes: 60,
                    status: if i == 0 {
                        "live".into()
                    } else {
                        "scheduled".into()
                    },
                })
                .collect();
            rsx! {
                Dashboard {
                    display_name: "Tee".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 8usize,
                    upcoming,
                    range_days: 7,
                    today: chrono::NaiveDate::from_ymd_opt(2026, 11, 5),
                    tenant_role: Some(TenantRole::Teacher),
                    on_range_change: move |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Nov 5 – Nov 12, 2026"), "{html}");
        assert!(html.contains("sessions in the next 7 days"), "{html}");
        assert!(
            html.contains("Lecture 0") && html.contains("Lecture 5"),
            "{html}"
        );
        assert!(!html.contains("Lecture 6"), "list should cap at 6: {html}");
        assert!(html.contains("+2 more in this range"), "{html}");
        assert!(html.contains("Calc 1 · 60 min"), "{html}");
        assert!(html.contains("upcoming-item-live"), "{html}");
        assert!(
            html.contains("30 days") && html.contains("90 days"),
            "{html}"
        );
        assert!(html.contains("aria-pressed=\"true\""), "{html}");
    }

    #[test]
    fn organization_admin_gets_operations_not_owner_billing() {
        assert_eq!(
            dashboard_audience(Some(TenantRole::OrgAdmin), false),
            DashboardAudience::Administrator
        );
        assert_eq!(
            dashboard_audience(Some(TenantRole::OrgOwner), false),
            DashboardAudience::Owner
        );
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
            html.contains("Turn your workspace into an academy"),
            "setup banner missing: {html}"
        );
        assert!(
            html.contains("/onboarding"),
            "onboarding link missing: {html}"
        );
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
                        subject_name: None,
                        class_start_time: None,
                        class_end_time: None,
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
        assert!(
            !html.contains("/onboarding"),
            "onboarding link leaked: {html}"
        );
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
                        subject_name: None,
                        class_start_time: None,
                        class_end_time: None,
                    }],
                    upcoming_count: 2usize,
                    tenant_role: Some(TenantRole::Teacher),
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

    #[test]
    fn teaching_metric_hidden_for_pure_students() {
        fn app() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Stu".to_string(),
                    courses: vec![EnrolledCourse {
                        course_id: "abc".into(),
                        slug: "calc-1".into(),
                        title: "Calc 1".into(),
                        status: "published".into(),
                        role: "student".into(),
                        next_session_at: None,
                        subject_name: None,
                        class_start_time: None,
                        class_end_time: None,
                    }],
                    upcoming_count: 1usize,
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains("Teaching"),
            "Teaching metric leaked onto a student dashboard: {html}"
        );
    }

    #[test]
    fn upcoming_copy_pluralizes() {
        fn one_session() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Stu".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 1usize,
                    tenant_role: Some(TenantRole::Teacher),
                }
            }
        }
        fn two_sessions() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Stu".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 2usize,
                    tenant_role: Some(TenantRole::Teacher),
                }
            }
        }
        let mut one = VirtualDom::new(one_session);
        one.rebuild_in_place();
        let html = dioxus_ssr::render(&one);
        assert!(
            html.contains("session in the next 30 days"),
            "singular copy missing: {html}"
        );
        assert!(html.contains(">1<"), "singular count missing: {html}");

        let mut two = VirtualDom::new(two_sessions);
        two.rebuild_in_place();
        let html = dioxus_ssr::render(&two);
        assert!(
            html.contains("sessions in the next 30 days"),
            "plural copy missing: {html}"
        );
        assert!(html.contains(">2<"), "plural count missing: {html}");
    }

    #[test]
    fn learner_and_ta_actions_are_role_appropriate() {
        fn learner() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Stu".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                    tenant_role: Some(TenantRole::Student),
                }
            }
        }
        fn teaching_assistant() -> Element {
            rsx! {
                Dashboard {
                    display_name: "Alex".to_string(),
                    courses: Vec::<EnrolledCourse>::new(),
                    upcoming_count: 0usize,
                    tenant_role: Some(TenantRole::Ta),
                }
            }
        }

        let mut learner_dom = VirtualDom::new(learner);
        learner_dom.rebuild_in_place();
        let learner_html = dioxus_ssr::render(&learner_dom);
        assert!(learner_html.contains("Learning home"));
        assert!(learner_html.contains("Join a course"));
        assert!(!learner_html.contains("Manage academy"));

        let mut ta_dom = VirtualDom::new(teaching_assistant);
        ta_dom.rebuild_in_place();
        let ta_html = dioxus_ssr::render(&ta_dom);
        assert!(ta_html.contains("Teaching workspace"));
        assert!(ta_html.contains("No assigned courses yet"));
        assert!(!ta_html.contains("Create course"));
    }
}
