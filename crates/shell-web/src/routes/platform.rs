// crates/shell-web/src/routes/platform.rs
//
// Platform SUPER-ADMIN console. Restricted to PLATFORM admins only — org admins
// are explicitly NOT allowed here (unlike the per-tenant /admin surfaces, which
// also admit OrgAdmin). The backend `/v1/platform/*` endpoints 403 everyone who
// is not a platform admin; this page gates client-side too so a non-platform
// user sees a Forbidden panel rather than a wall of failed fetches.
//
// Body: a kinetics `DataTable` of every tenant (Name / Slug / Status / Members
// / Plan / Created) with a per-row Suspend/Activate button below it (PATCH
// status active<->suspended, refreshing the list on success), plus a
// "Provision tenant" form (slug / name / admin_email) that POSTs a new tenant
// and refreshes the list. Follows the project-wide four-state UX: loading,
// error, empty, and loaded.
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{use_toast_sender, Button, ButtonVariant, Input, PageHeader, ToastLevel};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::api::TenantSummaryDto;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

/// Build the read-only tenant directory DataTable. Pure so it's SSR-testable
/// without a live ApiContext.
fn tenant_table(tenants: &[TenantSummaryDto]) -> Element {
    let columns = vec![
        DataTableColumn::new("name", "Name"),
        DataTableColumn::new("slug", "Slug"),
        DataTableColumn::new("status", "Status"),
        DataTableColumn::new("members", "Members"),
        DataTableColumn::new("plan", "Plan"),
        DataTableColumn::new("created", "Created"),
    ];
    let rows: Vec<DataTableRow> = tenants
        .iter()
        .map(|t| {
            let plan = t
                .plan_id
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "—".into());
            DataTableRow::new(
                t.id.clone(),
                vec![
                    t.name.clone(),
                    t.slug.clone(),
                    t.status.clone(),
                    t.member_count.to_string(),
                    plan,
                    t.created_at.clone(),
                ],
            )
        })
        .collect();
    rsx! {
        DataTable {
            columns,
            rows,
            caption: format!("{} tenants", tenants.len()),
        }
    }
}

/// The target status for the per-row toggle button, given the current status.
/// Suspended tenants are re-activated; everything else (active / trialing) is
/// suspended. Pure so the button label + PATCH payload stay in lock-step and
/// are unit-testable.
fn toggle_target(status: &str) -> &'static str {
    if status == "suspended" {
        "active"
    } else {
        "suspended"
    }
}

/// The action label shown on the per-row toggle button for a given status.
fn toggle_label(status: &str) -> &'static str {
    if status == "suspended" {
        "Activate"
    } else {
        "Suspend"
    }
}

/// The Forbidden panel shown to non-platform-admins (org admins included).
/// Pure so the role gate is SSR-testable without a router/navigator.
fn forbidden_panel() -> Element {
    rsx! {
        div { class: "container",
            h1 { "Forbidden" }
            p { "You don't have permission to view the platform console." }
        }
    }
}

/// The body of the platform console: header + tenant directory (table + per-row
/// status toggles) + provision form. Pulled into its own component so it does
/// NOT call `use_navigator` (it reads only the context-provided ApiContext and
/// toast sender). That keeps it mountable in SSR tests with just the two context
/// providers — the parent `Platform` owns the navigator/redirect/gate. Only
/// rendered once the gate has confirmed the user is a platform admin.
#[component]
fn PlatformConsole() -> Element {
    let api = use_api();
    let toast = use_toast_sender();

    let mut tenants = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::platform_list_tenants(&api).await }
        }
    });

    // Provision form state.
    let mut new_slug = use_signal(String::new);
    let mut new_name = use_signal(String::new);
    let mut new_admin_email = use_signal(String::new);
    let mut provisioning = use_signal(|| false);

    let snap = tenants.read_unchecked();
    let directory: Element = match snap.as_ref() {
        Some(Ok(list)) if list.is_empty() => rsx! {
            p { class: "muted", "No tenants yet. Provision the first one below." }
        },
        Some(Ok(list)) => {
            let table = tenant_table(list);
            let api_for_toggle = api.clone();
            rsx! {
                {table}
                div { class: "platform-tenant-actions",
                    for t in list.iter() {
                        {
                            let id = t.id.clone();
                            let name = t.name.clone();
                            let status = t.status.clone();
                            let target = toggle_target(&status).to_string();
                            let label = toggle_label(&status).to_string();
                            // Suspend is destructive; Activate is the primary recovery.
                            let variant = if status == "suspended" {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Destructive
                            };
                            let api_row = api_for_toggle.clone();
                            rsx! {
                                div { class: "platform-tenant-action-row", key: "{id}",
                                    span { class: "platform-tenant-action-name", "{name}" }
                                    span { class: "platform-tenant-action-status muted", "{status}" }
                                    Button {
                                        label,
                                        variant,
                                        on_click: move |_| {
                                            let api = api_row.clone();
                                            let id = id.clone();
                                            let name = name.clone();
                                            let target = target.clone();
                                            let mut toast = toast;
                                            spawn(async move {
                                                match api::platform_set_tenant_status(&api, &id, &target).await {
                                                    Ok(_) => {
                                                        toast.push(
                                                            ToastLevel::Success,
                                                            "Tenant updated",
                                                            format!("{name} is now {target}."),
                                                        );
                                                        tenants.restart();
                                                    }
                                                    Err(err) => {
                                                        toast.push(
                                                            ToastLevel::Danger,
                                                            "Status change failed",
                                                            format!("{err}"),
                                                        );
                                                    }
                                                }
                                            });
                                        },
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Some(Err(e)) => rsx! {
            p { class: "error", "Could not load tenants: {e}" }
        },
        None => rsx! { p { "Loading tenants…" } },
    };
    drop(snap);

    let api_for_provision = api.clone();
    let provision_form: Element = rsx! {
        section { class: "platform-provision-section",
            h2 { "Provision tenant" }
            p { class: "muted",
                "Create a new workspace and seed its first org admin. The admin joins automatically the first time they sign in with the invited email."
            }
            form {
                class: "platform-provision-form",
                onsubmit: move |e: FormEvent| {
                    e.prevent_default();
                    let slug = new_slug.read().trim().to_string();
                    let name = new_name.read().trim().to_string();
                    let admin_email = new_admin_email.read().trim().to_string();
                    if slug.is_empty() || name.is_empty() || admin_email.is_empty() {
                        return;
                    }
                    let api = api_for_provision.clone();
                    let mut toast = toast;
                    provisioning.set(true);
                    spawn(async move {
                        match api::platform_create_tenant(&api, &slug, &name, &admin_email).await {
                            Ok(t) => {
                                toast.push(
                                    ToastLevel::Success,
                                    "Tenant provisioned",
                                    format!("{} ({}) is ready.", t.name, t.slug),
                                );
                                new_slug.set(String::new());
                                new_name.set(String::new());
                                new_admin_email.set(String::new());
                                tenants.restart();
                            }
                            Err(err) => {
                                toast.push(
                                    ToastLevel::Danger,
                                    "Provision failed",
                                    format!("{err}"),
                                );
                            }
                        }
                        provisioning.set(false);
                    });
                },
                label { "Slug" }
                Input {
                    value: new_slug.read().clone(),
                    placeholder: "acme".to_string(),
                    disabled: *provisioning.read(),
                    on_input: move |v: String| new_slug.set(v),
                }
                label { "Name" }
                Input {
                    value: new_name.read().clone(),
                    placeholder: "Acme Inc".to_string(),
                    disabled: *provisioning.read(),
                    on_input: move |v: String| new_name.set(v),
                }
                label { "Admin email" }
                Input {
                    value: new_admin_email.read().clone(),
                    input_type: "email".to_string(),
                    placeholder: "admin@acme.com".to_string(),
                    disabled: *provisioning.read(),
                    on_input: move |v: String| new_admin_email.set(v),
                }
                Button {
                    label: if *provisioning.read() { "Provisioning…".to_string() } else { "Provision tenant".to_string() },
                    button_type: "submit".to_string(),
                    disabled: *provisioning.read(),
                    on_click: move |_| {},
                }
            }
        }
    };

    rsx! {
        div { class: "platform-page",
            PageHeader {
                title: "Platform — Elementors".to_string(),
                kicker: "Super-admin".to_string(),
                subtitle: "Provision tenants and manage workspace lifecycle across the platform.".to_string(),
            }
            section { class: "platform-tenants-section",
                h2 { "Tenants" }
                { directory }
            }
            { provision_form }
        }
    }
}

#[component]
pub fn Platform() -> Element {
    let nav = use_navigator();
    let user_ctx = use_user_context();

    let user = match user_ctx.read().clone() {
        Some(u) => u,
        None => {
            nav.push(Route::Login {});
            return rsx! { p { "Redirecting…" } };
        }
    };

    // Platform-admin ONLY. Org admins are not allowed on this surface (unlike
    // the per-tenant /admin pages, which also admit OrgAdmin).
    if !user.is_platform_admin {
        return forbidden_panel();
    }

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
            PlatformConsole {}
        }
    }
}

#[cfg(test)]
mod ssr_tests {
    use super::*;

    fn sample() -> Vec<TenantSummaryDto> {
        vec![
            TenantSummaryDto {
                id: "t-1".into(),
                slug: "acme".into(),
                name: "Acme Inc".into(),
                status: "active".into(),
                created_at: "2026-01-01".into(),
                member_count: 42,
                plan_id: Some("plan_pro".into()),
            },
            TenantSummaryDto {
                id: "t-2".into(),
                slug: "globex".into(),
                name: "Globex".into(),
                status: "suspended".into(),
                created_at: "2026-02-02".into(),
                member_count: 3,
                plan_id: None,
            },
        ]
    }

    #[test]
    fn tenant_table_renders_columns_and_rows() {
        fn app_inner(tenants: Vec<TenantSummaryDto>) -> Element {
            tenant_table(&tenants)
        }
        let mut vdom = VirtualDom::new_with_props(app_inner, sample());
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-data-table"), "got: {html}");
        // Column headers.
        assert!(html.contains("Name"));
        assert!(html.contains("Slug"));
        assert!(html.contains("Status"));
        assert!(html.contains("Members"));
        assert!(html.contains("Plan"));
        assert!(html.contains("Created"));
        // Row data.
        assert!(html.contains("Acme Inc"));
        assert!(html.contains("acme"));
        assert!(html.contains("plan_pro"));
        assert!(html.contains("42"));
        // A tenant with no plan renders the placeholder.
        assert!(html.contains("Globex"));
        assert!(html.contains("—"));
    }

    #[test]
    fn toggle_target_and_label_flip_on_status() {
        assert_eq!(toggle_target("active"), "suspended");
        assert_eq!(toggle_target("trialing"), "suspended");
        assert_eq!(toggle_target("suspended"), "active");
        assert_eq!(toggle_label("active"), "Suspend");
        assert_eq!(toggle_label("suspended"), "Activate");
    }

    // --- Page-level role gating ---
    // The platform-admin path renders the console body (`PlatformConsole`),
    // which reads only the context-provided ApiContext + toast sender — no
    // navigator — so it mounts cleanly in SSR. The `use_resource` fetch yields
    // the native stub error (api::fetch_json only works on wasm32), so the
    // directory body shows its error state, but the page chrome, provision form,
    // and the "Tenants" section header all render regardless.
    //
    // The Forbidden path is exercised via the pure `forbidden_panel()` helper +
    // the `is_platform_admin` gate decision, avoiding the navigator the full
    // `Platform` component uses (which panics outside a Router in unit tests).

    use crate::contexts::UserContext;
    use design_system::ToastProvider;
    use features_courses::api::ApiContext;

    fn platform_admin() -> UserContext {
        UserContext {
            user_id: "pa-1".into(),
            display_name: "Platform Admin".into(),
            email: "pa@x".into(),
            tenant_role: Some(core_types::TenantRole::Teacher),
            is_platform_admin: true,
        }
    }

    fn org_admin() -> UserContext {
        UserContext {
            user_id: "oa-1".into(),
            display_name: "Org Admin".into(),
            email: "oa@x".into(),
            tenant_role: Some(core_types::TenantRole::OrgAdmin),
            is_platform_admin: false,
        }
    }

    /// Mount `PlatformConsole` with the context providers it reads (ApiContext +
    /// the toast sender provided by `ToastProvider`).
    fn mount_console() -> String {
        fn app() -> Element {
            use_context_provider(|| {
                Signal::new(ApiContext {
                    base_url: String::new(),
                    id_token: String::new(),
                })
            });
            rsx! {
                ToastProvider {
                    PlatformConsole {}
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    #[test]
    fn platform_page_renders_provision_form_and_table_for_platform_admin() {
        // The console body is what a platform admin sees once past the gate.
        assert!(platform_admin().is_platform_admin);
        let html = mount_console();
        // Page chrome.
        assert!(html.contains("Platform — Elementors"), "got: {html}");
        // Provision form fields render.
        assert!(html.contains("platform-provision-form"), "got: {html}");
        assert!(html.contains("Provision tenant"));
        assert!(html.contains("Admin email"));
        // The tenants section header is always present.
        assert!(html.contains("platform-tenants-section"));
        assert!(html.contains(">Tenants<"));
        // Not the Forbidden panel.
        assert!(!html.contains(">Forbidden<"), "got: {html}");
    }

    #[test]
    fn platform_page_forbidden_for_org_admin() {
        // Org admins are NOT platform admins → the gate fails and the page shows
        // the Forbidden panel rather than the console body.
        let user = org_admin();
        assert!(
            !user.is_platform_admin,
            "org admin must not be platform admin"
        );

        fn app() -> Element {
            forbidden_panel()
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains(">Forbidden<"), "got: {html}");
        assert!(!html.contains("platform-provision-form"), "got: {html}");
        assert!(!html.contains("Platform — Elementors"));
    }
}
