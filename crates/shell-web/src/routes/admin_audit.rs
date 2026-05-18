// crates/shell-web/src/routes/admin_audit.rs
//
// Admin audit-log viewer. Restricted to org-admin / platform-admin users.
// Renders most-recent events first with actor, action, resource, time.
use core_types::TenantRole;
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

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

    let events = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_audit_events(&api, Some(100), None).await }
        }
    });

    let snap = events.read_unchecked();
    let body: Element = match snap.as_ref() {
        Some(Ok(resp)) => {
            if resp.events.is_empty() {
                rsx! {
                    div { class: "admin-audit-page",
                        h1 { "Audit log" }
                        p { class: "muted",
                            "No events recorded yet. Significant actions (enrollment, file upload, recording publish, role change) will appear here as they occur."
                        }
                    }
                }
            } else {
                let events = resp.events.clone();
                rsx! {
                    div { class: "admin-audit-page",
                        h1 { "Audit log" }
                        p { class: "muted", "Most recent 100 events." }
                        table { class: "audit-table",
                            thead {
                                tr {
                                    th { "Time" }
                                    th { "Actor" }
                                    th { "Action" }
                                    th { "Resource" }
                                }
                            }
                            tbody {
                                for e in events.iter() {
                                    {
                                        let actor = e
                                            .actor_display_name
                                            .as_deref()
                                            .or(e.actor_email.as_deref())
                                            .unwrap_or("(unknown)");
                                        rsx! {
                                            tr { key: "{e.id}",
                                                td { "{e.occurred_at}" }
                                                td { "{actor}" }
                                                td { class: "audit-action", "{e.action}" }
                                                td { "{e.resource_type}/{e.resource_id}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Some(Err(e)) => rsx! { p { class: "error", "Could not load audit log: {e}" } },
        None => rsx! { p { "Loading audit log…" } },
    };
    drop(snap);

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
