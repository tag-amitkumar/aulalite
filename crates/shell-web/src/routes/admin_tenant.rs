// crates/shell-web/src/routes/admin_tenant.rs
//
// Admin tenant view: shows the current tenant's settings + memberships,
// with PATCH for settings and per-row role change.
use core_types::TenantRole;
use design_system::{use_toast_sender, ToastLevel};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

#[component]
pub fn AdminTenant() -> Element {
    let nav = use_navigator();
    let api = use_api();
    let user_ctx = use_user_context();
    let toast = use_toast_sender();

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
                p { "You don't have permission to view tenant settings." }
            }
        };
    }

    let mut tenant = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::get_my_tenant(&api).await }
        }
    });
    let mut memberships = use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move { api::list_tenant_memberships(&api).await }
        }
    });

    let mut editing_name = use_signal(String::new);
    let mut editing_rec_default = use_signal(|| true);
    let mut editing_retention = use_signal(|| 90i32);
    let mut name_loaded = use_signal(|| false);
    let mut saving_tenant = use_signal(|| false);

    let tenant_snap = tenant.read_unchecked();
    let mem_snap = memberships.read_unchecked();

    // Bootstrap edit signals from the loaded tenant once.
    if !*name_loaded.read() {
        if let Some(Ok(t)) = tenant_snap.as_ref() {
            editing_name.set(t.name.clone());
            editing_rec_default.set(t.recording_default);
            editing_retention.set(t.recording_retention_days);
            name_loaded.set(true);
        }
    }

    let body: Element = match (tenant_snap.as_ref(), mem_snap.as_ref()) {
        (Some(Ok(t)), Some(Ok(m))) => {
            let mems = m.memberships.clone();
            let api_for_save = api.clone();
            let api_for_member = api.clone();
            let t_slug = t.slug.clone();
            let t_status = t.status.clone();
            let t_created = t.created_at.clone();
            rsx! {
                div { class: "admin-tenant-page",
                    h1 { "Tenant settings" }
                    form {
                        class: "tenant-settings-form",
                        onsubmit: move |e: FormEvent| {
                            e.prevent_default();
                            let api = api_for_save.clone();
                            let mut toast = toast;
                            let body = api::PatchTenantBody {
                                name: Some(editing_name.read().clone()),
                                recording_default: Some(*editing_rec_default.read()),
                                recording_retention_days: Some(*editing_retention.read()),
                            };
                            saving_tenant.set(true);
                            spawn(async move {
                                match api::patch_my_tenant(&api, &body).await {
                                    Ok(_) => {
                                        toast.push(
                                            ToastLevel::Success,
                                            "Tenant updated",
                                            "Settings saved.",
                                        );
                                        tenant.restart();
                                    }
                                    Err(err) => {
                                        toast.push(
                                            ToastLevel::Danger,
                                            "Save failed",
                                            format!("{err}"),
                                        );
                                    }
                                }
                                saving_tenant.set(false);
                            });
                        },
                        label { "Display name" }
                        input {
                            value: "{editing_name}",
                            disabled: *saving_tenant.read(),
                            oninput: move |e| editing_name.set(e.value()),
                        }
                        label {
                            input {
                                r#type: "checkbox",
                                checked: *editing_rec_default.read(),
                                disabled: *saving_tenant.read(),
                                onchange: move |e| {
                                    editing_rec_default.set(e.value() == "true");
                                },
                            }
                            " Default new sessions to record"
                        }
                        label { "Recording retention (days, 1-3650)" }
                        input {
                            r#type: "number",
                            min: "1",
                            max: "3650",
                            value: "{editing_retention}",
                            disabled: *saving_tenant.read(),
                            oninput: move |e| {
                                if let Ok(n) = e.value().parse::<i32>() {
                                    editing_retention.set(n);
                                }
                            },
                        }
                        button {
                            r#type: "submit",
                            disabled: *saving_tenant.read(),
                            if *saving_tenant.read() { "Saving…" } else { "Save" }
                        }
                    }

                    h2 { "Read-only meta" }
                    dl { class: "tenant-meta",
                        dt { "Slug" }
                        dd { "{t_slug}" }
                        dt { "Status" }
                        dd { "{t_status}" }
                        dt { "Created" }
                        dd { "{t_created}" }
                    }

                    h2 { "Members ({mems.len()})" }
                    table { class: "membership-table",
                        thead {
                            tr {
                                th { "Name" }
                                th { "Email" }
                                th { "Role" }
                                th { "Status" }
                                th { "Joined" }
                            }
                        }
                        tbody {
                            for m in mems.iter() {
                                {
                                    let user_id = m.user_id.clone();
                                    let role = m.role.clone();
                                    let status = m.status.clone();
                                    let api_for_row = api_for_member.clone();
                                    let name = m
                                        .display_name
                                        .clone()
                                        .unwrap_or_else(|| "(no name)".into());
                                    let email = m.email.clone().unwrap_or_default();
                                    rsx! {
                                        tr { key: "{m.user_id}",
                                            td { "{name}" }
                                            td { "{email}" }
                                            td {
                                                {
                                                    let api_role_change = api_for_row.clone();
                                                    let user_id_change = user_id.clone();
                                                    rsx! {
                                                        select {
                                                            value: "{role}",
                                                            onchange: move |e| {
                                                                let api = api_role_change.clone();
                                                                let uid = user_id_change.clone();
                                                                let new_role = e.value();
                                                                let mut toast = toast;
                                                                spawn(async move {
                                                                    let body = api::PatchMembershipBody {
                                                                        role: Some(new_role.clone()),
                                                                        ..Default::default()
                                                                    };
                                                                    match api::patch_tenant_membership(
                                                                        &api, &uid, &body,
                                                                    ).await {
                                                                        Ok(_) => {
                                                                            toast.push(
                                                                                ToastLevel::Success,
                                                                                "Role updated",
                                                                                format!("New role: {new_role}"),
                                                                            );
                                                                            memberships.restart();
                                                                        }
                                                                        Err(err) => {
                                                                            toast.push(
                                                                                ToastLevel::Danger,
                                                                                "Role change failed",
                                                                                format!("{err}"),
                                                                            );
                                                                        }
                                                                    }
                                                                });
                                                            },
                                                            option { value: "org_admin", "org_admin" }
                                                            option { value: "teacher", "teacher" }
                                                            option { value: "ta", "ta" }
                                                            option { value: "student", "student" }
                                                            option { value: "parent", "parent" }
                                                        }
                                                    }
                                                }
                                            }
                                            td {
                                                {
                                                    let api_status_change = api_for_row.clone();
                                                    let user_id_change = user_id.clone();
                                                    rsx! {
                                                        select {
                                                            value: "{status}",
                                                            onchange: move |e| {
                                                                let api = api_status_change.clone();
                                                                let uid = user_id_change.clone();
                                                                let new_status = e.value();
                                                                let mut toast = toast;
                                                                spawn(async move {
                                                                    let body = api::PatchMembershipBody {
                                                                        status: Some(new_status.clone()),
                                                                        ..Default::default()
                                                                    };
                                                                    match api::patch_tenant_membership(
                                                                        &api, &uid, &body,
                                                                    ).await {
                                                                        Ok(_) => {
                                                                            toast.push(
                                                                                ToastLevel::Success,
                                                                                "Status updated",
                                                                                format!("New status: {new_status}"),
                                                                            );
                                                                            memberships.restart();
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
                                                            option { value: "active", "active" }
                                                            option { value: "invited", "invited" }
                                                            option { value: "suspended", "suspended" }
                                                        }
                                                    }
                                                }
                                            }
                                            td { "{m.joined_at}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (Some(Err(e)), _) => rsx! { p { class: "error", "Could not load tenant: {e}" } },
        (_, Some(Err(e))) => rsx! { p { class: "error", "Could not load memberships: {e}" } },
        _ => rsx! { p { "Loading tenant…" } },
    };
    drop(tenant_snap);
    drop(mem_snap);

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
