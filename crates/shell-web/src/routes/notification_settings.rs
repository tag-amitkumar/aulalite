// crates/shell-web/src/routes/notification_settings.rs
//
// Per-user notification preferences. Available to every signed-in role (the
// backend `/v1/me/notification-preferences` family is self-service and authed).
// Renders three channel Switches — In-app, Email, Push — bound to
// get/set_notification_preferences, persisting on every toggle with a success
// toast (or a danger toast + local revert on failure).
//
// Follows the project-wide four-state UX: loading (skeleton), error, and loaded
// (there is no "empty" state — preferences always default to all-true).
use design_system::{
    use_toast_sender, Card, PageHeader, SkeletonCard, Switch, ToastLevel,
};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::api::PrefDto;
use features_courses::app_shell::{AppShell, ShellUser};

use crate::route_enum::Route;
use crate::routes::{use_api, use_user_context};

/// One labelled preference row: a title + helper text on the left, a Switch on
/// the right. Pure/presentational so it's SSR-testable.
fn pref_row(title: &str, help: &str, checked: bool, on_change: EventHandler<bool>) -> Element {
    rsx! {
        div { class: "notif-pref-row",
            div { class: "notif-pref-row-text",
                span { class: "notif-pref-row-title", "{title}" }
                span { class: "notif-pref-row-help", "{help}" }
            }
            Switch {
                checked,
                on_change: move |v| on_change.call(v),
            }
        }
    }
}

#[component]
pub fn NotificationSettings() -> Element {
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

    // Local editable state: None until the initial fetch resolves.
    let mut prefs = use_signal(|| None::<PrefDto>);
    let mut load_error = use_signal(|| None::<String>);
    let saving = use_signal(|| false);

    // Initial load.
    use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move {
                match api::get_notification_preferences(&api).await {
                    Ok(p) => prefs.set(Some(p)),
                    Err(e) => load_error.set(Some(format!("{e}"))),
                }
            }
        }
    });

    // Persist the full preference triple, optimistically updating local state
    // and reverting on failure.
    let save = {
        let api = api.clone();
        move |next: PrefDto| {
            let api = api.clone();
            let mut prefs = prefs;
            let mut saving = saving;
            let mut toast = toast;
            let prev = prefs.read().clone();
            prefs.set(Some(next.clone()));
            saving.set(true);
            spawn(async move {
                match api::set_notification_preferences(
                    &api,
                    next.email_enabled,
                    next.push_enabled,
                    next.in_app_enabled,
                )
                .await
                {
                    Ok(saved) => {
                        prefs.set(Some(saved));
                        toast.push(
                            ToastLevel::Success,
                            "Preferences saved",
                            "Your notification settings have been updated.",
                        );
                    }
                    Err(err) => {
                        // Revert to the pre-edit state so the UI stays truthful.
                        prefs.set(prev);
                        toast.push(
                            ToastLevel::Danger,
                            "Could not save",
                            format!("{err}"),
                        );
                    }
                }
                saving.set(false);
            });
        }
    };

    let content: Element = match (prefs.read().clone(), load_error.read().clone()) {
        (Some(p), _) => {
            let in_app = p.in_app_enabled;
            let email = p.email_enabled;
            let push = p.push_enabled;

            let save_in_app = save.clone();
            let save_email = save.clone();
            let save_push = save.clone();
            let base = p.clone();
            let base_email = p.clone();
            let base_push = p.clone();

            rsx! {
                Card {
                    div { class: "notif-pref-list",
                        {pref_row(
                            "In-app notifications",
                            "Show notifications in the bell menu.",
                            in_app,
                            EventHandler::new(move |v: bool| {
                                save_in_app(PrefDto { in_app_enabled: v, ..base.clone() });
                            }),
                        )}
                        {pref_row(
                            "Email notifications",
                            "Send important updates to your email.",
                            email,
                            EventHandler::new(move |v: bool| {
                                save_email(PrefDto { email_enabled: v, ..base_email.clone() });
                            }),
                        )}
                        {pref_row(
                            "Push notifications",
                            "Send push notifications to your devices.",
                            push,
                            EventHandler::new(move |v: bool| {
                                save_push(PrefDto { push_enabled: v, ..base_push.clone() });
                            }),
                        )}
                    }
                }
            }
        }
        (None, Some(e)) => rsx! {
            p { class: "error", "Could not load notification preferences: {e}" }
        },
        (None, None) => rsx! {
            SkeletonCard { height: "200px".to_string() }
        },
    };

    let body = rsx! {
        div { class: "notif-settings-page",
            PageHeader {
                title: "Notifications".to_string(),
                kicker: "Settings".to_string(),
                subtitle: "Choose how you'd like to be notified.".to_string(),
            }
            { content }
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

    #[test]
    fn pref_row_renders_title_help_and_switch() {
        fn app() -> Element {
            pref_row(
                "Email notifications",
                "Send important updates to your email.",
                true,
                EventHandler::new(|_| {}),
            )
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Email notifications"), "title missing: {html}");
        assert!(
            html.contains("Send important updates"),
            "help text missing: {html}"
        );
        // The Switch primitive renders with the ds-switch class and reflects
        // the checked state.
        assert!(html.contains("ds-switch"), "switch missing: {html}");
        assert!(html.contains("checked"), "checked state missing: {html}");
    }

    #[test]
    fn three_pref_rows_render_all_channels() {
        // Render the loaded body shape (all three channel rows) the way the
        // page composes them, without needing a live ApiContext.
        fn app() -> Element {
            let p = PrefDto {
                email_enabled: true,
                push_enabled: false,
                in_app_enabled: true,
            };
            rsx! {
                div {
                    {pref_row("In-app notifications", "Show notifications in the bell menu.", p.in_app_enabled, EventHandler::new(|_| {}))}
                    {pref_row("Email notifications", "Send important updates to your email.", p.email_enabled, EventHandler::new(|_| {}))}
                    {pref_row("Push notifications", "Send push notifications to your devices.", p.push_enabled, EventHandler::new(|_| {}))}
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("In-app notifications"));
        assert!(html.contains("Email notifications"));
        assert!(html.contains("Push notifications"));
        // Three switches rendered.
        assert_eq!(html.matches("ds-switch-input").count(), 3, "got: {html}");
    }
}
