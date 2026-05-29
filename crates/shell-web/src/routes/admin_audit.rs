// crates/shell-web/src/routes/admin_audit.rs
//
// Admin audit-log viewer. Restricted to org-admin / platform-admin users.
// Renders most-recent events first as a kinetics `DataTable` and supports
// cursor pagination: `list_audit_events` accepts a `before` cursor and returns
// events oldest-bound by it. The cursor for the next page is the `occurred_at`
// of the last (oldest) event currently loaded. "Load more" appends the next
// page; when a page returns fewer than the requested limit we stop offering it.
use core_types::TenantRole;
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::api::AuditEventDto;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

const PAGE_SIZE: i64 = 50;

/// Build the audit DataTable. Pure so it's SSR-testable.
fn audit_table(events: &[AuditEventDto]) -> Element {
    let columns = vec![
        DataTableColumn::new("when", "When"),
        DataTableColumn::new("actor", "Actor"),
        DataTableColumn::new("action", "Action"),
        DataTableColumn::new("resource", "Resource"),
    ];
    let rows: Vec<DataTableRow> = events
        .iter()
        .map(|e| {
            let actor = e
                .actor_display_name
                .as_deref()
                .or(e.actor_email.as_deref())
                .unwrap_or("(unknown)")
                .to_string();
            DataTableRow::new(
                e.id.clone(),
                vec![
                    e.occurred_at.clone(),
                    actor,
                    e.action.clone(),
                    format!("{}/{}", e.resource_type, e.resource_id),
                ],
            )
        })
        .collect();
    rsx! {
        DataTable {
            columns,
            rows,
            caption: "Audit events".to_string(),
        }
    }
}

#[component]
pub fn AdminAudit() -> Element {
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

    let is_admin = user.is_platform_admin
        || matches!(user.tenant_role, Some(TenantRole::OrgAdmin));
    if !is_admin {
        return rsx! {
            div { class: "container",
                h1 { "Forbidden" }
                p { "You don't have permission to view the audit log." }
            }
        };
    }

    // Accumulated events across pages, plus pagination state.
    let mut events = use_signal(Vec::<AuditEventDto>::new);
    let mut loading = use_signal(|| true);
    let mut load_error = use_signal(|| None::<String>);
    // Whether more pages may exist (last page was full).
    let mut has_more = use_signal(|| false);
    let mut loaded_once = use_signal(|| false);

    // Initial load (runs once).
    {
        let api = api.clone();
        use_effect(move || {
            if *loaded_once.read() {
                return;
            }
            loaded_once.set(true);
            let api = api.clone();
            spawn(async move {
                loading.set(true);
                load_error.set(None);
                match api::list_audit_events(&api, Some(PAGE_SIZE), None).await {
                    Ok(resp) => {
                        has_more.set(resp.events.len() as i64 >= PAGE_SIZE);
                        events.set(resp.events);
                    }
                    Err(e) => load_error.set(Some(format!("{e}"))),
                }
                loading.set(false);
            });
        });
    }

    // "Load more" handler: fetch the next page using the oldest event's
    // occurred_at as the `before` cursor, then append.
    let api_more = api.clone();
    let load_more = move |_| {
        let api = api_more.clone();
        let cursor = events.read().last().map(|e| e.occurred_at.clone());
        let Some(cursor) = cursor else { return };
        spawn(async move {
            loading.set(true);
            load_error.set(None);
            match api::list_audit_events(&api, Some(PAGE_SIZE), Some(&cursor)).await {
                Ok(resp) => {
                    has_more.set(resp.events.len() as i64 >= PAGE_SIZE);
                    events.write().extend(resp.events);
                }
                Err(e) => load_error.set(Some(format!("{e}"))),
            }
            loading.set(false);
        });
    };

    let is_loading = *loading.read();
    let err = load_error.read().clone();
    let evs = events.read().clone();
    let more = *has_more.read();

    let body: Element = match (&err, is_loading, evs.is_empty()) {
        // Error with no data loaded.
        (Some(e), _, true) => rsx! {
            div { class: "admin-audit-page",
                h1 { "Audit log" }
                p { class: "error", "Could not load audit log: {e}" }
            }
        },
        // Initial loading (no data yet).
        (None, true, true) => rsx! {
            div { class: "admin-audit-page",
                h1 { "Audit log" }
                p { "Loading audit log…" }
            }
        },
        // Loaded but empty.
        (None, false, true) => rsx! {
            div { class: "admin-audit-page",
                h1 { "Audit log" }
                p { class: "muted",
                    "No events recorded yet. Significant actions (enrollment, file upload, recording publish, role change) will appear here as they occur."
                }
            }
        },
        // Loaded with data (possibly mid-load-more or with a soft error).
        _ => {
            let table = audit_table(&evs);
            rsx! {
                div { class: "admin-audit-page",
                    h1 { "Audit log" }
                    p { class: "muted", "{evs.len()} events loaded, most recent first." }
                    {table}
                    if let Some(e) = &err {
                        p { class: "error", "Could not load more: {e}" }
                    }
                    if more {
                        button {
                            class: "linkish",
                            disabled: is_loading,
                            onclick: load_more,
                            if is_loading { "Loading…" } else { "Load more" }
                        }
                    }
                }
            }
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

    fn sample() -> Vec<AuditEventDto> {
        vec![AuditEventDto {
            id: "ev-1".into(),
            actor_user_id: "u-1".into(),
            actor_email: Some("a@x".into()),
            actor_display_name: Some("Ada".into()),
            action: "course.created".into(),
            resource_type: "course".into(),
            resource_id: "c-1".into(),
            metadata: None,
            occurred_at: "2026-05-29T00:00:00Z".into(),
        }]
    }

    #[test]
    fn audit_table_renders_data_table() {
        fn app_inner(events: Vec<AuditEventDto>) -> Element {
            audit_table(&events)
        }
        let mut vdom = VirtualDom::new_with_props(app_inner, sample());
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-data-table"), "got: {html}");
        assert!(html.contains("Ada"));
        assert!(html.contains("course.created"));
        assert!(html.contains("course/c-1"));
        assert!(html.contains("When"));
    }
}
