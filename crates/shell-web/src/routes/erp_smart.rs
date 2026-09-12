// crates/shell-web/src/routes/erp_smart.rs
//
// AulaLite smart-suite pages under `/admin/erp/smart/*`. Same shape as
// `routes/erp.rs`: every page is restricted to org admins (the backend 403s
// everyone else); each page renders an `AppShell` + `PageHeader` and
// delegates to the matching `features-courses::erp_smart_*` panel, which owns
// DTOs, fetching, and the four-state UX. `can_write` is derived from
// `UserContext::can_manage_organization` so write buttons never render for
// viewers — the server stays authoritative.
use design_system::{Card, CardDescription, CardHeader, CardTitle, PageHeader};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::erp_smart_ops::OpsSmartPanel;
use features_courses::erp_smart_predict::{PredictSmartPanel, SmartPredictSection};

use crate::route_enum::Route;
use crate::routes::use_user_context;

macro_rules! erp_smart_page {
    ($name:ident, $title:literal, $kicker:literal, $subtitle:literal, $panel:expr) => {
        #[component]
        pub fn $name() -> Element {
            let nav = use_navigator();
            let user_ctx = use_user_context();

            // SSR-safe redirect: side-effect lives in use_effect, render only
            // shows a placeholder.
            let user_opt = user_ctx.read().clone();
            if user_opt.is_none() {
                let nav2 = nav.clone();
                use_effect(move || {
                    nav2.push(Route::Login {});
                });
                return rsx! { p { "Redirecting…" } };
            }
            let user = user_opt.unwrap();
            if !user.can_manage_organization() {
                return rsx! {
                    div { class: "container",
                        h1 { "Forbidden" }
                        p { "You don't have permission to view this Smart ERP page." }
                    }
                };
            }

            let can_write = user.can_manage_organization();
            let shell_user = ShellUser {
                display_name: user.display_name.clone(),
                email: user.email.clone(),
                tenant_role: user.tenant_role,
                is_platform_admin: user.is_platform_admin,
            };
            let panel = ($panel)(can_write);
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
                    div { class: "erp-page",
                        PageHeader {
                            title: $title.to_string(),
                            kicker: $kicker.to_string(),
                            subtitle: $subtitle.to_string(),
                        }
                        {panel}
                    }
                }
            }
        }
    };
}

fn smart_hub_card(href: &str, title: &str, blurb: &str) -> Element {
    rsx! {
        a { class: "admin-hub-card", href: "{href}",
            Card {
                interactive: true,
                CardHeader {
                    CardTitle { "{title}" }
                    CardDescription { "{blurb}" }
                }
            }
        }
    }
}

/// Hub grid linking to every smart-suite surface. Not a route: the routed
/// `ErpSmartHub` below wraps it in the same auth/admin guard and `AppShell`
/// chrome as every other smart page. Context-free so it stays SSR-testable.
#[component]
pub fn SmartHubGrid() -> Element {
    rsx! {
        div { class: "admin-hub-grid",
            {smart_hub_card("/admin/erp/smart/ai", "Smart AI", "Prediction suite overview: enrolment, dropout, fees, triage, and OCR intake.")}
            {smart_hub_card("/admin/erp/smart/predict", "Smart Predict", "Admission-funnel enrolment likelihood and top at-risk leads.")}
            {smart_hub_card("/admin/erp/smart/learn", "Smart Learn", "Dropout risk board for active students.")}
            {smart_hub_card("/admin/erp/smart/engage", "Smart Engage", "Grievance triage queue: classify, route, and assign.")}
            {smart_hub_card("/admin/erp/smart/ops", "Smart Ops", "Solver, workload, substitutes, GPS, forecasts, HR signals, family Q&A.")}
        }
    }
}

erp_smart_page!(
    ErpSmartHub,
    "Smart suite",
    "ERP · Intelligence",
    "Prediction, learning, engagement, and operations surfaces.",
    |_can_write: bool| rsx! { SmartHubGrid {} }
);

erp_smart_page!(
    ErpSmartAi,
    "Smart AI",
    "ERP · Intelligence",
    "Prediction suite overview: enrolment, dropout, fees, triage, and OCR intake.",
    |can_write: bool| rsx! { PredictSmartPanel { can_write, section: SmartPredictSection::All } }
);

erp_smart_page!(
    ErpSmartPredict,
    "Smart Predict",
    "ERP · Intelligence",
    "Admission-funnel enrolment likelihood and the top at-risk leads.",
    |can_write: bool| rsx! { PredictSmartPanel { can_write, section: SmartPredictSection::Enrol } }
);

erp_smart_page!(
    ErpSmartLearn,
    "Smart Learn",
    "ERP · Intelligence",
    "Dropout risk signals computed from attendance, work, and fees.",
    |can_write: bool| rsx! { PredictSmartPanel { can_write, section: SmartPredictSection::Dropout } }
);

erp_smart_page!(
    ErpSmartEngage,
    "Smart Engage",
    "ERP · Intelligence",
    "Grievance triage: classify, route, and assign support tickets.",
    |can_write: bool| rsx! { PredictSmartPanel { can_write, section: SmartPredictSection::Triage } }
);

erp_smart_page!(
    ErpSmartOps,
    "Smart Ops",
    "ERP · Intelligence",
    "Solver, workload, substitutes, GPS telemetry, forecasts, HR signals, and family Q&A.",
    |can_write: bool| rsx! { OpsSmartPanel { can_write } }
);

#[cfg(test)]
mod ssr_tests {
    use super::*;

    #[test]
    fn smart_hub_links_every_surface() {
        // `SmartHubGrid`, not the routed `ErpSmartHub`: the routed wrapper
        // reads `UserContextSignal` from context, which a bare `VirtualDom`
        // does not provide.
        fn app() -> Element {
            rsx! { SmartHubGrid {} }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        for href in [
            "/admin/erp/smart/ai",
            "/admin/erp/smart/predict",
            "/admin/erp/smart/learn",
            "/admin/erp/smart/engage",
            "/admin/erp/smart/ops",
        ] {
            assert!(html.contains(href), "missing {href}: {html}");
        }
        assert!(html.contains("ds-card"), "got: {html}");
    }
}
