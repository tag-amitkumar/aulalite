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
    use_toast_sender, Button, ButtonVariant, Card, PageHeader, SkeletonCard, Switch, ToastLevel,
};
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api;
use features_courses::api::PrefDto;
use features_courses::app_shell::{AppShell, ShellUser};
use features_courses::{PrivacySettings, SecuritySettings};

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

/// The "Browser notifications" affordance: a labelled row + an "Enable browser
/// notifications" button. Pure/presentational so it's SSR-testable; the click
/// handler is supplied by the caller (wasm wires it to the FCM bridge, SSR/test
/// passes a no-op).
fn browser_push_section(busy: bool, on_enable: EventHandler<()>) -> Element {
    rsx! {
        div { class: "notif-pref-row",
            div { class: "notif-pref-row-text",
                span { class: "notif-pref-row-title", "Browser notifications" }
                span { class: "notif-pref-row-help",
                    "Get push notifications in this browser, even when AulaLite isn't open."
                }
            }
            Button {
                label: "Enable browser notifications".to_string(),
                variant: ButtonVariant::Secondary,
                loading: busy,
                on_click: move |_| on_enable.call(()),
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

    // Leaderboard visibility (gamification opt-out, tenant-wide). Loaded
    // separately from notification prefs; saved on toggle with optimistic
    // update + revert-on-failure, mirroring the channel switches.
    let mut lb_visible = use_signal(|| None::<bool>);
    let mut lb_error = use_signal(|| None::<String>);
    use_resource({
        let api = api.clone();
        move || {
            let api = api.clone();
            async move {
                match api::get_leaderboard_opt_out(&api).await {
                    Ok(o) => lb_visible.set(Some(!o.opted_out)),
                    Err(e) => lb_error.set(Some(format!("{e}"))),
                }
            }
        }
    });
    let save_lb = {
        let api = api.clone();
        move |visible: bool| {
            let api = api.clone();
            let mut lb_visible = lb_visible;
            let mut toast = toast;
            let prev = *lb_visible.read();
            lb_visible.set(Some(visible));
            spawn(async move {
                match api::put_leaderboard_opt_out(&api, !visible).await {
                    Ok(saved) => {
                        lb_visible.set(Some(!saved.opted_out));
                        toast.push(
                            ToastLevel::Success,
                            "Preference saved",
                            if visible {
                                "You will appear on course leaderboards."
                            } else {
                                "You are now hidden from all leaderboards."
                            },
                        );
                    }
                    Err(err) => {
                        lb_visible.set(prev);
                        toast.push(ToastLevel::Danger, "Could not save", format!("{err}"));
                    }
                }
            });
        }
    };

    // Browser-push enrollment state + handler. On wasm, clicking "Enable
    // browser notifications" drives the FCM JS bridge (register SW + request
    // permission + fetch token) and registers the token with the backend.
    let push_busy = use_signal(|| false);
    let enable_browser_push = {
        let api = api.clone();
        move |_: ()| {
            let _api = api.clone();
            let mut push_busy = push_busy;
            let mut toast = toast;
            #[cfg(target_arch = "wasm32")]
            {
                if *push_busy.read() {
                    return;
                }
                push_busy.set(true);
                spawn(async move {
                    match platform_bridge::web::fcm_request_token().await {
                        Ok(Some(token)) => {
                            // Permission granted (or already granted) and a token
                            // was issued — (re)register it with the backend.
                            match api::register_device_token(&_api, &token, "web").await {
                                Ok(()) => toast.push(
                                    ToastLevel::Success,
                                    "Browser notifications enabled",
                                    "This browser will now receive push notifications.",
                                ),
                                Err(err) => toast.push(
                                    ToastLevel::Danger,
                                    "Could not enable",
                                    format!("{err}"),
                                ),
                            }
                        }
                        // Gracefully disabled: either no VAPID key is configured
                        // or the user denied/dismissed the permission prompt.
                        Ok(None) => toast.push(
                            ToastLevel::Info,
                            "Push isn't configured yet",
                            "Browser push notifications aren't available, or permission was not granted.",
                        ),
                        Err(err) => toast.push(
                            ToastLevel::Danger,
                            "Could not enable",
                            format!("{err}"),
                        ),
                    }
                    push_busy.set(false);
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                // No browser/service-worker on the server; the affordance is a
                // no-op outside wasm. Silence unused-capture warnings.
                let _ = (&mut push_busy, &mut toast);
            }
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
            let enable_push = enable_browser_push.clone();
            let push_is_busy = *push_busy.read();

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
                        {browser_push_section(
                            push_is_busy,
                            EventHandler::new(move |_| enable_push(())),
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

    // Privacy section: leaderboard visibility. Hidden entirely while loading
    // or on error — it's a secondary control with its own home on the
    // leaderboard tab, so a failure here shouldn't degrade the page.
    let privacy_section: Element = match (*lb_visible.read(), lb_error.read().clone()) {
        (Some(visible), _) => {
            let save_lb = save_lb.clone();
            rsx! {
                h2 { class: "notif-settings-section-title", "Privacy" }
                Card {
                    div { class: "notif-pref-list",
                        {pref_row(
                            "Show me on leaderboards",
                            "Appear in course leaderboards. Turning this off hides you across all courses.",
                            visible,
                            EventHandler::new(move |v: bool| save_lb(v)),
                        )}
                    }
                }
            }
        }
        _ => rsx! {},
    };

    let body = rsx! {
        div { class: "notif-settings-page",
            PageHeader {
                title: "Notifications".to_string(),
                kicker: "Settings".to_string(),
                subtitle: "Choose how you'd like to be notified.".to_string(),
            }
            { content }
            { privacy_section }
            SecuritySettings {}
            PrivacySettings {
                on_signed_out: move |_| {
                    #[cfg(target_arch = "wasm32")]
                    {
                        use platform_bridge::PlatformBridge;
                        spawn(async move { let _ = platform_bridge::web::WebBridge.sign_out().await; });
                    }
                    nav.push(Route::Login {});
                },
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

    #[test]
    fn browser_push_section_renders_enable_affordance() {
        // The "Enable browser notifications" button + helper copy must render so
        // users have a discoverable way to opt into FCM web push.
        fn app() -> Element {
            browser_push_section(false, EventHandler::new(|_| {}))
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Enable browser notifications"),
            "enable button label missing: {html}"
        );
        assert!(
            html.contains("Browser notifications"),
            "section title missing: {html}"
        );
        // Rendered as a design-system button.
        assert!(html.contains("ds-button"), "button missing: {html}");
    }
}
