// crates/shell-web/src/routes/erp.rs
//
// AulaLite ERP console pages under `/admin/erp/*`. Every page is restricted to
// org admins (the backend 403s everyone else); each page renders an `AppShell`
// + `PageHeader` and delegates to the matching `features-courses::erp_*`
// panel, which owns DTOs, fetching, and the four-state UX. `can_write` is
// derived from `UserContext::can_manage_organization` so write buttons never
// render for viewers — the server stays authoritative.
use design_system::{Card, CardDescription, CardHeader, CardTitle, PageHeader};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

/// Resolve the current academic year for the admissions funnel: fetch the
/// year list, prefer `is_current`, fall back to a manual picker. Never passes
/// an empty `academic_year_id` to `AdmissionsPanel`.
#[component]
fn ErpAdmissionsYearGate(can_write: bool) -> Element {
    let api = use_api();
    let mut override_year = use_signal(String::new);
    let years = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { features_courses::erp_foundation::list_academic_years(&api, 50, 0).await }
        }
    });
    let body: Element = match &*years.read() {
        None => rsx! { p { "Loading academic years…" } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load academic years: {e}" } },
        Some(Ok(list)) if list.is_empty() => rsx! {
            p { class: "muted", "Create an academic year first, then add admission leads." }
        },
        Some(Ok(list)) => {
            let years_list: Vec<features_courses::erp_foundation::AcademicYearDto> = list.clone();
            let current = years_list
                .iter()
                .find(|y| y.is_current)
                .map(|y| y.id.clone())
                .or_else(|| years_list.first().map(|y| y.id.clone()))
                .unwrap_or_default();
            let selected = if override_year().is_empty() {
                current
            } else {
                override_year()
            };
            let selected_value = selected.clone();
            rsx! {
                div { class: "erp-filters",
                    label { r#for: "erp-year", "Academic year" }
                    select {
                        id: "erp-year",
                        value: "{selected_value}",
                        onchange: move |evt| override_year.set(evt.value()),
                        for y in years_list {
                            option { key: "{y.id}", value: "{y.id}", "{y.name}" }
                        }
                    }
                }
                if selected.is_empty() {
                    p { class: "muted", "Pick an academic year to continue." }
                } else {
                    features_courses::erp_admissions::AdmissionsPanel {
                        can_write,
                        academic_year_id: selected,
                    }
                }
            }
        }
    };
    body
}

macro_rules! erp_page {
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
                        p { "You don't have permission to view this ERP page." }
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

erp_page!(
    ErpHome,
    "ERP console",
    "Workspace administration",
    "School operations: structure, admissions, finance, people, and campus services.",
    |_can_write: bool| rsx! { ErpHub {} }
);

fn erp_hub_card(href: &str, title: &str, blurb: &str) -> Element {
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

/// Hub grid linking to every ERP surface. Pure so it's SSR-testable.
#[component]
pub fn ErpHub() -> Element {
    rsx! {
        div { class: "admin-hub-grid",
            {erp_hub_card("/admin/erp/campuses", "Campuses", "Campuses, buildings, and locations.")}
            {erp_hub_card("/admin/erp/years", "Years & terms", "Academic years, terms, and the current year.")}
            {erp_hub_card("/admin/erp/admissions", "Admissions", "Leads, follow-ups, and applications.")}
            {erp_hub_card("/admin/erp/students", "Students", "Applications, enrolment, and student records.")}
            {erp_hub_card("/admin/erp/fees", "Fees & finance", "Fee structures, invoices, payments, expenses.")}
            {erp_hub_card("/admin/erp/staff", "Staff & HR", "Staff profiles, leaves, and attendance.")}
            {erp_hub_card("/admin/erp/timetable", "Timetable", "Rooms, weekly slots, and bookings.")}
            {erp_hub_card("/admin/erp/exams", "Exams", "Exams, papers, marks, and report cards.")}
            {erp_hub_card("/admin/erp/library", "Library", "Catalog and loans.")}
            {erp_hub_card("/admin/erp/transport", "Transport", "Vehicles and routes.")}
            {erp_hub_card("/admin/erp/hostel", "Hostel", "Blocks and allocations.")}
            {erp_hub_card("/admin/erp/inventory", "Inventory", "Stock items and ledger.")}
            {erp_hub_card("/admin/erp/circulars", "Circulars & PTM", "Announcements and parent-teacher slots.")}
            {erp_hub_card("/admin/erp/grievances", "Grievances", "Tickets, workflow, and threads.")}
            {erp_hub_card("/admin/erp/compliance", "Vault & compliance", "Documents and compliance reports.")}
        }
    }
}

erp_page!(
    ErpCampuses,
    "Campuses",
    "ERP · Foundation",
    "Campuses, the building blocks of the school structure.",
    |can_write: bool| rsx! { features_courses::erp_foundation::CampusesPanel { can_write } }
);

erp_page!(
    ErpYears,
    "Years & terms",
    "ERP · Foundation",
    "Academic years, terms, and the current-year switch.",
    |can_write: bool| rsx! {
        features_courses::erp_foundation::YearsPanel { can_write }
        features_courses::erp_foundation::ProgramsPanel { can_write }
    }
);

erp_page!(
    ErpAdmissions,
    "Admissions",
    "ERP · Admissions",
    "Enquiry funnel: leads, stages, and follow-ups.",
    |can_write: bool| rsx! { ErpAdmissionsYearGate { can_write } }
);

erp_page!(
    ErpStudents,
    "Students",
    "ERP · Admissions",
    "Applications, decisions, enrolment, and student records.",
    |can_write: bool| rsx! { features_courses::erp_admissions::StudentsPanel { can_write } }
);

erp_page!(
    ErpFees,
    "Fees & finance",
    "ERP · Finance",
    "Fee structures, invoices, payments, and expenses.",
    |can_write: bool| rsx! { features_courses::erp_finance::FinancePanel { can_write } }
);

erp_page!(
    ErpStaff,
    "Staff & HR",
    "ERP · People",
    "Staff directory, leave inbox, and attendance.",
    |can_write: bool| rsx! { features_courses::erp_people::StaffPanel { can_write } }
);

erp_page!(
    ErpTimetable,
    "Timetable",
    "ERP · Scheduling",
    "Rooms, weekly slots, and ad-hoc bookings.",
    |can_write: bool| rsx! { features_courses::erp_timetable::TimetablePanel { can_write } }
);

erp_page!(
    ErpExams,
    "Exams",
    "ERP · Assessment",
    "Exams, papers, marks entry, and report cards.",
    |can_write: bool| rsx! { features_courses::erp_exams::ExamsPanel { can_write } }
);

erp_page!(
    ErpLibrary,
    "Library",
    "ERP · Campus",
    "Book catalog, issue, and returns.",
    |can_write: bool| rsx! { features_courses::erp_campus_ops::LibraryPanel { can_write } }
);

erp_page!(
    ErpTransport,
    "Transport",
    "ERP · Campus",
    "Vehicles and transport routes.",
    |can_write: bool| rsx! { features_courses::erp_campus_ops::TransportPanel { can_write } }
);

erp_page!(
    ErpHostel,
    "Hostel",
    "ERP · Campus",
    "Hostel blocks and bed allocations.",
    |can_write: bool| rsx! { features_courses::erp_campus_ops::HostelPanel { can_write } }
);

erp_page!(
    ErpInventory,
    "Inventory",
    "ERP · Campus",
    "Stock items and the movement ledger.",
    |can_write: bool| rsx! { features_courses::erp_campus_ops::InventoryPanel { can_write } }
);

erp_page!(
    ErpCirculars,
    "Circulars & PTM",
    "ERP · Communications",
    "School announcements and parent-teacher meeting slots.",
    |can_write: bool| rsx! { features_courses::erp_comms::CircularsPanel { can_write } }
);

erp_page!(
    ErpGrievances,
    "Grievances",
    "ERP · Communications",
    "Support tickets, status workflow, and threads.",
    |can_write: bool| rsx! { features_courses::erp_comms::GrievancesPanel { can_write } }
);

erp_page!(
    ErpCompliance,
    "Vault & compliance",
    "ERP · Communications",
    "Document vault verification and compliance reports.",
    |can_write: bool| rsx! { features_courses::erp_comms::CompliancePanel { can_write } }
);

#[cfg(test)]
mod ssr_tests {
    use super::*;

    #[test]
    fn erp_hub_links_every_surface() {
        fn app() -> Element {
            rsx! { ErpHub {} }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        for href in [
            "/admin/erp/campuses",
            "/admin/erp/years",
            "/admin/erp/admissions",
            "/admin/erp/students",
            "/admin/erp/fees",
            "/admin/erp/staff",
            "/admin/erp/timetable",
            "/admin/erp/exams",
            "/admin/erp/library",
            "/admin/erp/transport",
            "/admin/erp/hostel",
            "/admin/erp/inventory",
            "/admin/erp/circulars",
            "/admin/erp/grievances",
            "/admin/erp/compliance",
        ] {
            assert!(html.contains(href), "missing {href}: {html}");
        }
        assert!(html.contains("ds-card"), "got: {html}");
    }
}
