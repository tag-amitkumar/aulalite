// crates/shell-web/src/routes/portal_role.rs
//! Role chooser: "Continue as Teacher / Student / Organization".
//!
//! The choice only decides which sign-in page and membership the user asks
//! for. The server checks it against the account's real memberships
//! (`POST /v1/me/select-role`); every page and API keeps its own capability
//! checks, so changing the URL or the choice grants nothing.

use design_system::{Card, PageHeader, PageHeaderVariant};
use dioxus::prelude::*;
use features_courses::api::{self, ApiContext};

use crate::contexts::UserContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalRole {
    Teacher,
    Student,
    Organization,
}

impl PortalRole {
    pub const ALL: [PortalRole; 3] = [
        PortalRole::Teacher,
        PortalRole::Student,
        PortalRole::Organization,
    ];

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "teacher" => Some(Self::Teacher),
            "student" => Some(Self::Student),
            "organization" => Some(Self::Organization),
            _ => None,
        }
    }

    /// URL segment and the role name the server's select-role API expects.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Teacher => "teacher",
            Self::Student => "student",
            Self::Organization => "organization",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Teacher => "Teacher",
            Self::Student => "Student",
            Self::Organization => "Organization",
        }
    }

    pub fn continue_label(self) -> String {
        format!("Continue as {}", self.label())
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Self::Teacher => "Teach your assigned courses, run live classes and grade work.",
            Self::Student => "Open your enrolled courses, live classes and assignments.",
            Self::Organization => {
                "Manage teachers, students, courses and enrollments for your organization."
            }
        }
    }

    /// The portal a tenant role signs in through (TAs use the teacher portal).
    pub fn for_tenant_role(role: &str) -> Option<Self> {
        match role {
            "teacher" | "ta" => Some(Self::Teacher),
            "student" => Some(Self::Student),
            "org_owner" | "org_admin" => Some(Self::Organization),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChooserMode {
    Login,
    Signup,
}

/// Explain a rejected role choice using the account's real roles.
pub fn mismatch_message(selected: PortalRole, actual: &[String]) -> String {
    let mut portals: Vec<PortalRole> = Vec::new();
    for role in actual {
        if let Some(portal) = PortalRole::for_tenant_role(role) {
            if !portals.contains(&portal) {
                portals.push(portal);
            }
        }
    }
    if portals.is_empty() {
        if actual.iter().any(|role| role == "parent") {
            return "This is a parent or guardian account. Use the family sign in instead."
                .to_string();
        }
        return format!(
            "This account has no {} access yet. Ask your organization for an invitation, then sign in again.",
            selected.label().to_lowercase()
        );
    }
    let choices: Vec<String> = portals
        .iter()
        .map(|portal| format!("“{}”", portal.continue_label()))
        .collect();
    format!(
        "This account is registered as a {}, not as a {}. Choose {} to sign in.",
        portals[0].label(),
        selected.label(),
        choices.join(" or ")
    )
}

/// Why a role-checked sign-in did not complete.
#[derive(Debug)]
pub enum RoleSignInError {
    /// The account has no membership for the chosen role (already signed out).
    Mismatch(String),
    Api(api::ApiError),
}

/// Validate the chosen portal on the server, select the matching workspace
/// and load the user. On a mismatch the user is signed out again.
pub async fn complete_role_sign_in(
    api: &ApiContext,
    role: PortalRole,
) -> Result<UserContext, RoleSignInError> {
    // A workspace remembered from an earlier session must not decide which
    // membership is checked; the server picks the one matching the role.
    api::set_selected_workspace_id(None);
    match api::select_role(api, role.slug()).await {
        Ok(selected) => {
            api::set_selected_workspace_id(Some(&selected.tenant_id));
            let dto = api::get_me(api).await.map_err(RoleSignInError::Api)?;
            Ok(UserContext::from_dto(dto))
        }
        Err(err) => match api::role_mismatch_roles(&err) {
            Some(actual) => {
                crate::routes::sign_out_with_device_cleanup(api.clone()).await;
                Err(RoleSignInError::Mismatch(mismatch_message(role, &actual)))
            }
            None => Err(RoleSignInError::Api(err)),
        },
    }
}

/// The three role choices, linking to `/login/{role}` or `/signup/{role}`.
#[component]
pub fn RoleChooser(mode: ChooserMode) -> Element {
    let (base, title, subtitle) = match mode {
        ChooserMode::Login => (
            "/login",
            "Sign in",
            "Choose how you use the academy, then sign in with your account.",
        ),
        ChooserMode::Signup => (
            "/signup",
            "Create your account",
            "Choose your role. Teachers and students join the organization that invited them; choose Organization to start your own academy.",
        ),
    };
    rsx! {
        div { class: "auth-screen auth-login-card role-chooser",
            Card {
                PageHeader {
                    kicker: "AulaLite Academy".to_string(),
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    variant: PageHeaderVariant::Hero,
                }
                nav { class: "role-chooser-options", "aria-label": "Choose your role",
                    for role in PortalRole::ALL {
                        a {
                            key: "{role.slug()}",
                            class: "role-chooser-option",
                            href: "{base}/{role.slug()}",
                            strong { "{role.continue_label()}" }
                            span { "{role.blurb()}" }
                        }
                    }
                }
                nav { class: "auth-links",
                    if mode == ChooserMode::Login {
                        a { class: "auth-link", href: "/signup", "New here? Create your account" }
                        a { class: "auth-link", href: "/parent/login", "Parent or guardian? Use family sign in" }
                    } else {
                        a { class: "auth-link", href: "/login", "Already have an account? Sign in" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_role_slugs_round_trip_and_reject_unknown() {
        for role in PortalRole::ALL {
            assert_eq!(PortalRole::from_slug(role.slug()), Some(role));
        }
        assert_eq!(PortalRole::from_slug("teacher"), Some(PortalRole::Teacher));
        assert_eq!(PortalRole::from_slug("student"), Some(PortalRole::Student));
        assert_eq!(
            PortalRole::from_slug("organization"),
            Some(PortalRole::Organization)
        );
        assert_eq!(PortalRole::from_slug("admin"), None);
        assert_eq!(PortalRole::from_slug(""), None);
        assert_eq!(PortalRole::Teacher.continue_label(), "Continue as Teacher");
        assert_eq!(
            PortalRole::Organization.continue_label(),
            "Continue as Organization"
        );
    }

    #[test]
    fn mismatch_message_names_actual_role() {
        let message = mismatch_message(PortalRole::Organization, &["student".to_string()]);
        assert!(message.contains("Student"), "{message}");
        assert!(message.contains("Continue as Student"), "{message}");

        let teacher = mismatch_message(PortalRole::Student, &["ta".to_string()]);
        assert!(teacher.contains("Continue as Teacher"), "{teacher}");

        let owner = mismatch_message(PortalRole::Teacher, &["org_owner".to_string()]);
        assert!(owner.contains("Continue as Organization"), "{owner}");

        let none = mismatch_message(PortalRole::Student, &[]);
        assert!(none.contains("invitation"), "{none}");
    }

    #[test]
    fn role_chooser_lists_three_choices() {
        fn app() -> Element {
            rsx! { RoleChooser { mode: ChooserMode::Login } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        for role in PortalRole::ALL {
            assert!(html.contains(&role.continue_label()), "{html}");
            assert!(html.contains(&format!("/login/{}", role.slug())), "{html}");
        }
        assert!(html.contains("/parent/login"), "{html}");
    }

    #[test]
    fn signup_chooser_links_to_role_signup() {
        fn app() -> Element {
            rsx! { RoleChooser { mode: ChooserMode::Signup } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        for role in PortalRole::ALL {
            assert!(html.contains(&format!("/signup/{}", role.slug())), "{html}");
        }
        // Self-service signup is on: an organization is no longer invite-only.
        assert!(html.contains("start your own academy"), "{html}");
    }
}
