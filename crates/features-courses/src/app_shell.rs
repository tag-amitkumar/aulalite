// crates/features-courses/src/app_shell.rs
use crate::command_palette::CommandPalette;
use crate::notification_bell::NotificationBell;
use design_system::{AulaLogo, UiIcon, UiIconView};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct ShellUser {
    pub display_name: String,
    pub email: String,
    pub tenant_role: Option<core_types::TenantRole>,
    pub is_platform_admin: bool,
}

#[derive(Props, Clone, PartialEq)]
pub struct AppShellProps {
    pub user: ShellUser,
    pub on_signout: EventHandler<()>,
    pub children: Element,
}

#[component]
pub fn AppShell(props: AppShellProps) -> Element {
    let role = props.user.tenant_role.clone();
    let on_signout = props.on_signout.clone();

    let mut menu = match role.clone() {
        Some(core_types::TenantRole::OrgAdmin) => vec![
            ("Dashboard", "/", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
            ("All Tenant Courses", "/courses?scope=all", UiIcon::Settings),
        ],
        Some(core_types::TenantRole::Teacher) => vec![
            ("Dashboard", "/", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
        ],
        Some(core_types::TenantRole::Ta) => vec![
            ("Dashboard", "/", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
        ],
        Some(core_types::TenantRole::Student) | None => vec![
            ("Dashboard", "/", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
            ("My Schedule", "/schedule", UiIcon::Schedule),
            ("Redeem Code", "/redeem", UiIcon::Redeem),
        ],
        Some(core_types::TenantRole::Parent) => {
            vec![
                ("Dashboard", "/", UiIcon::Dashboard),
                ("My Children", "/parent", UiIcon::People),
            ]
        }
    };

    // Common items shown to every role (appended after the role-specific links
    // so existing per-role entries are preserved). The Notifications link is the
    // discoverable entry point to the notification-preferences settings page.
    menu.push(("Notifications", "/settings/notifications", UiIcon::Settings));

    // Admin section: shown only to platform admins or org admins. Appended so
    // existing per-role links are preserved.
    let is_admin =
        props.user.is_platform_admin || role == Some(core_types::TenantRole::OrgAdmin);
    if is_admin {
        menu.extend([
            ("Admin", "/admin", UiIcon::Settings),
            ("Analytics", "/admin/analytics", UiIcon::Dashboard),
            ("Billing", "/admin/billing", UiIcon::Redeem),
            ("Members", "/admin/tenant", UiIcon::People),
            ("Audit log", "/admin/audit", UiIcon::File),
            ("Files", "/admin/files", UiIcon::File),
        ]);
    }

    // Role info handed to the global command palette so its Admin group is
    // gated exactly like the sidebar nav above.
    let palette_role = role.clone();
    let palette_is_platform_admin = props.user.is_platform_admin;

    rsx! {
        div { class: "app-shell-layout",
            // Global command palette (Cmd-K / Ctrl-K). Mounted once here so the
            // shortcut and the palette are available on every authed screen.
            CommandPalette {
                tenant_role: palette_role,
                is_platform_admin: palette_is_platform_admin,
            }
            aside { class: "app-side",
                div { class: "app-brand",
                    AulaLogo { class: "app-brand-logo".to_string(), compact: false }
                }
                nav { class: "app-nav", aria_label: "Primary navigation",
                    for (label, href, icon) in &menu {
                        a { class: "nav-link", href: "{href}",
                            UiIconView { icon: icon.clone(), title: Some(label.to_string()) }
                            span { "{label}" }
                        }
                    }
                }
            }
            main { class: "app-main",
                header { class: "app-topbar",
                    div { class: "app-topbar-title",
                        span { class: "topbar-kicker", "Workspace" }
                        // Discoverability hint for the global command palette.
                        kbd { class: "topbar-cmdk-hint", title: "Open command palette", "Ctrl K" }
                    }
                    div { class: "user-menu",
                        NotificationBell {}
                        div { class: "user-meta",
                            span { class: "user-name", "{props.user.display_name}" }
                            span { class: "user-email", "{props.user.email}" }
                        }
                        button { class: "linkish", onclick: move |_| on_signout.call(()), "Sign out" }
                    }
                }
                section { class: "app-content", {props.children} }
            }
        }
    }
}

#[cfg(test)]
mod ssr_tests {
    use super::*;

    #[test]
    fn app_shell_renders_admin_menu() {
        fn app() -> Element {
            rsx! {
                AppShell {
                    user: ShellUser {
                        display_name: "Admin".into(),
                        email: "a@x".into(),
                        tenant_role: Some(core_types::TenantRole::OrgAdmin),
                        is_platform_admin: false,
                    },
                    on_signout: |_| {},
                    div { "child" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("All Tenant Courses"));
        assert!(html.contains("child"));
        // Admin section links are present for an org-admin.
        assert!(html.contains(">Admin<"));
        assert!(html.contains("/admin\""));
        assert!(html.contains("Audit log"));
        // Analytics link is in the admin section.
        assert!(html.contains("/admin/analytics\""));
        assert!(html.contains(">Analytics<"));
        // Billing link is in the admin section.
        assert!(html.contains("/admin/billing\""));
        assert!(html.contains(">Billing<"));
    }

    #[test]
    fn app_shell_renders_admin_menu_for_platform_admin() {
        // A platform admin whose tenant role is not OrgAdmin still sees Admin.
        fn app() -> Element {
            rsx! {
                AppShell {
                    user: ShellUser {
                        display_name: "PA".into(),
                        email: "pa@x".into(),
                        tenant_role: Some(core_types::TenantRole::Teacher),
                        is_platform_admin: true,
                    },
                    on_signout: |_| {},
                    div {}
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains(">Admin<"));
        assert!(html.contains("Audit log"));
    }

    #[test]
    fn app_shell_renders_parent_menu() {
        fn app() -> Element {
            rsx! {
                AppShell {
                    user: ShellUser {
                        display_name: "Parent".into(),
                        email: "p@x".into(),
                        tenant_role: Some(core_types::TenantRole::Parent),
                        is_platform_admin: false,
                    },
                    on_signout: |_| {},
                    div {}
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        // A parent sees both Dashboard and the new My Children link.
        assert!(html.contains("My Children"));
        assert!(html.contains("/parent\""));
        assert!(html.contains(">Dashboard<"));
        // A parent must NOT see the Admin section or student-only links.
        assert!(!html.contains("/admin\""));
        assert!(!html.contains("Redeem Code"));
    }

    #[test]
    fn app_shell_renders_student_menu() {
        fn app() -> Element {
            rsx! {
                AppShell {
                    user: ShellUser {
                        display_name: "Stu".into(),
                        email: "s@x".into(),
                        tenant_role: Some(core_types::TenantRole::Student),
                        is_platform_admin: false,
                    },
                    on_signout: |_| {},
                    div {}
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Redeem Code"));
        assert!(!html.contains("All Tenant Courses"));
        // A student must NOT see the Admin section.
        assert!(!html.contains("/admin\""));
        assert!(!html.contains("Audit log"));
    }
}
