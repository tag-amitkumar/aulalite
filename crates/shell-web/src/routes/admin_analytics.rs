// crates/shell-web/src/routes/admin_analytics.rs
//
// Org-wide analytics dashboard. Restricted to org-admin / platform-admin users
// (the backend `/v1/analytics/overview` endpoint 403s everyone else). Renders a
// PageHeader plus a responsive grid of kinetics `MetricCard` tiles summarizing
// the tenant. Follows the project-wide four-state UX: loading skeletons,
// error, (no empty state — the overview always returns numbers), and loaded.
use core_types::TenantRole;
use design_system::kinetics_ui::{MetricCard, MetricTone};
use design_system::{PageHeader, SkeletonCard};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::api::OverviewDto;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

/// Build the grid of metric tiles from the overview rollup. Pure so it's
/// SSR-testable without a live ApiContext.
fn overview_grid(o: &OverviewDto) -> Element {
    rsx! {
        div { class: "admin-analytics-grid",
            MetricCard {
                label: "Courses".to_string(),
                value: o.courses_total.to_string(),
                delta: format!("{} published", o.courses_published),
                tone: MetricTone::Neutral,
            }
            MetricCard {
                label: "Students".to_string(),
                value: o.members_students.to_string(),
                tone: MetricTone::Info,
            }
            MetricCard {
                label: "Teachers".to_string(),
                value: o.members_teachers.to_string(),
                delta: format!("{} TAs", o.members_tas),
                tone: MetricTone::Info,
            }
            MetricCard {
                label: "Sessions (30d)".to_string(),
                value: o.sessions_last_30d.to_string(),
                delta: format!("{} ended all-time", o.sessions_ended_total),
                tone: MetricTone::Success,
            }
            MetricCard {
                label: "Recordings".to_string(),
                value: o.recordings_available.to_string(),
                tone: MetricTone::Neutral,
            }
            MetricCard {
                label: "Assignments".to_string(),
                value: o.assignments_total.to_string(),
                tone: MetricTone::Neutral,
            }
            MetricCard {
                label: "Submissions".to_string(),
                value: o.submissions_total.to_string(),
                delta: format!("{} graded", o.submissions_graded),
                tone: MetricTone::Warning,
            }
        }
    }
}

/// Skeleton placeholder grid shown while the overview loads.
fn loading_grid() -> Element {
    rsx! {
        div { class: "admin-analytics-grid",
            for _ in 0..7 {
                SkeletonCard { height: "120px".to_string() }
            }
        }
    }
}

#[component]
pub fn AdminAnalytics() -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();

    let user = match user_ctx.read().clone() {
        Some(u) => u,
        None => {
            nav.push(Route::Login {});
            return rsx! { p { "Redirecting…" } };
        }
    };

    let is_admin =
        user.is_platform_admin || matches!(user.tenant_role, Some(TenantRole::OrgAdmin));
    if !is_admin {
        return rsx! {
            div { class: "container",
                h1 { "Forbidden" }
                p { "You don't have permission to view analytics." }
            }
        };
    }

    let overview = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::get_analytics_overview(&api).await }
        }
    });

    let snap = overview.read_unchecked();
    let grid: Element = match snap.as_ref() {
        Some(Ok(o)) => overview_grid(o),
        Some(Err(e)) => rsx! {
            p { class: "error", "Could not load analytics: {e}" }
        },
        None => loading_grid(),
    };
    drop(snap);

    let body = rsx! {
        div { class: "admin-analytics-page",
            PageHeader {
                title: "Analytics".to_string(),
                kicker: "Workspace administration".to_string(),
                subtitle: "Tenant-wide rollup of courses, members, sessions, and coursework.".to_string(),
            }
            { grid }
        }
    };

    let shell_user = ShellUser {
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        tenant_role: user.tenant_role.clone(),
        is_platform_admin: user.is_platform_admin,
    };

    rsx! {
        AppShell {
            user: shell_user,
            on_signout: move |_| {
                #[cfg(target_arch = "wasm32")]
                {
                    use platform_bridge::PlatformBridge;
                    spawn(async move { let _ = platform_bridge::web::WebBridge.sign_out().await; });
                }
                nav.push(Route::Login {});
            },
            { body }
        }
    }
}

#[cfg(test)]
mod ssr_tests {
    use super::*;

    fn sample() -> OverviewDto {
        OverviewDto {
            courses_total: 12,
            courses_published: 7,
            members_students: 340,
            members_teachers: 18,
            members_tas: 5,
            members_parents: 22,
            sessions_last_30d: 64,
            sessions_ended_total: 410,
            recordings_available: 88,
            assignments_total: 130,
            submissions_total: 980,
            submissions_graded: 720,
        }
    }

    #[test]
    fn overview_grid_renders_metric_cards() {
        fn app_inner(o: OverviewDto) -> Element {
            overview_grid(&o)
        }
        let mut vdom = VirtualDom::new_with_props(app_inner, sample());
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-metric-card"), "got: {html}");
        // Headline values render.
        assert!(html.contains("Courses"));
        assert!(html.contains("7 published"));
        assert!(html.contains("Students"));
        assert!(html.contains("340"));
        assert!(html.contains("Sessions (30d)"));
        assert!(html.contains("720 graded"));
    }

    #[test]
    fn loading_grid_renders_skeletons() {
        fn app_inner() -> Element {
            loading_grid()
        }
        let mut vdom = VirtualDom::new(app_inner);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-skeleton-card"), "got: {html}");
    }
}
