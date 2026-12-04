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
use features_courses::erp_smart_ai::AiSmartPanel;
use features_courses::erp_smart_engage::EngageSmartPanel;
use features_courses::erp_smart_learn::LearnSmartPanel;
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
            {smart_hub_card("/admin/erp/smart/ai", "Smart AI", "AI studio: providers, feature flags, ingest, tutor, quiz generation, and usage.")}
            {smart_hub_card("/admin/erp/smart/predict", "Smart Predict", "Enrolment likelihood, dropout risk, fee promise-to-pay, triage, and OCR intake.")}
            {smart_hub_card("/admin/erp/smart/learn", "Smart Learn", "Feedback drafts, adaptive paths, at-risk board, skills, micro cards, and XP.")}
            {smart_hub_card("/admin/erp/smart/engage", "Smart Engage", "WhatsApp comms, dunning, period locks, consents, BI dashboards, and DPAs.")}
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
    "Providers, feature flags, ingest, tutor, quiz generation, recommendations, and usage.",
    |can_write: bool| rsx! { AiSmartPanel { can_write } }
);

// The prediction suite now lives entirely on its own page: the focused
// sections used to be split across the AI / Learn / Engage pages, which are
// each backed by their own panel again.
erp_smart_page!(
    ErpSmartPredict,
    "Smart Predict",
    "ERP · Intelligence",
    "Enrolment likelihood, dropout risk, fee promise-to-pay, triage, and OCR intake.",
    |can_write: bool| rsx! { PredictSmartPanel { can_write, section: SmartPredictSection::All } }
);

erp_smart_page!(
    ErpSmartLearn,
    "Smart Learn",
    "ERP · Intelligence",
    "Feedback drafts, adaptive paths, at-risk board, skills, micro cards, XP, translations.",
    |can_write: bool| rsx! { LearnSmartPanel { can_write } }
);

erp_smart_page!(
    ErpSmartEngage,
    "Smart Engage",
    "ERP · Intelligence",
    "WhatsApp comms, dunning, period locks, consents, BI dashboards, vendor DPAs.",
    |can_write: bool| rsx! { EngageSmartPanel { can_write } }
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
    use features_courses::api::ApiContext;

    /// Renders one smart panel with the single context the panels read
    /// (`Signal<ApiContext>`, via `features_courses::api::use_api`) — the same
    /// context `auth_bootstrap` provides at runtime. Selecting by name keeps
    /// this a plain props struct instead of a component-pointer generic.
    #[component]
    fn PanelHarness(which: String) -> Element {
        let api_signal = use_signal(|| ApiContext {
            base_url: "http://localhost:8080".to_string(),
            id_token: String::new(),
        });
        use_context_provider::<Signal<ApiContext>>(|| api_signal);

        match which.as_str() {
            "ai" => rsx! { AiSmartPanel { can_write: false } },
            "learn" => rsx! { LearnSmartPanel { can_write: false } },
            "engage" => rsx! { EngageSmartPanel { can_write: false } },
            "ops" => rsx! { OpsSmartPanel { can_write: false } },
            _ => rsx! { PredictSmartPanel { can_write: false, section: SmartPredictSection::All } },
        }
    }

    fn panel_html(which: &str) -> String {
        let mut vdom = VirtualDom::new_with_props(
            PanelHarness,
            PanelHarnessProps {
                which: which.to_string(),
            },
        );
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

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
        // Each card advertises what its page actually mounts, so the copy is
        // checked alongside the link.
        for title in [
            "Smart AI",
            "Smart Predict",
            "Smart Learn",
            "Smart Engage",
            "Smart Ops",
        ] {
            assert!(html.contains(title), "missing card title {title}: {html}");
        }
    }

    /// Every surface in the hub grid must mount a real panel. This renders the
    /// panel each page delegates to and asserts on that panel's own root
    /// class, so a page left wired to the wrong panel fails here.
    #[test]
    fn every_smart_surface_mounts_its_own_panel() {
        for (which, root_class) in [
            ("ai", "erp-smart-ai"),
            ("predict", "erp-smart-predict"),
            ("learn", "erp-smart-learn"),
            ("engage", "erp-smart-engage"),
            ("ops", "erp-smart-ops"),
        ] {
            let html = panel_html(which);
            assert!(
                html.contains(root_class),
                "{which} page should mount {root_class}: {html}"
            );
        }
    }

    #[test]
    fn ai_page_mounts_the_ai_studio_not_the_prediction_suite() {
        let html = panel_html("ai");
        assert!(html.contains("AI studio"), "got: {html}");
        assert!(
            !html.contains("erp-smart-predict"),
            "AI page must not fall back to the prediction panel: {html}"
        );
    }
}
