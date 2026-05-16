// crates/features-courses/src/app_shell.rs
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

    let menu = match role {
        Some(core_types::TenantRole::OrgAdmin) => vec![
            ("Dashboard", "/dashboard", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
            ("All Tenant Courses", "/courses?scope=all", UiIcon::Settings),
        ],
        Some(core_types::TenantRole::Teacher) => vec![
            ("Dashboard", "/dashboard", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
        ],
        Some(core_types::TenantRole::Ta) => vec![
            ("Dashboard", "/dashboard", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
        ],
        Some(core_types::TenantRole::Student) | None => vec![
            ("Dashboard", "/dashboard", UiIcon::Dashboard),
            ("My Courses", "/courses", UiIcon::Courses),
            ("My Schedule", "/schedule", UiIcon::Schedule),
            ("Redeem Code", "/redeem", UiIcon::Redeem),
        ],
        Some(core_types::TenantRole::Parent) => {
            vec![("Dashboard", "/dashboard", UiIcon::Dashboard)]
        }
    };

    rsx! {
        div { class: "app-shell-layout",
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
                    }
                    div { class: "user-menu",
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
    }
}
