// crates/shell-web/src/routes/signup.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::{self, ApiContext};

use crate::contexts::UserContextSignal;
use crate::route_enum::Route;
use crate::routes::portal_role::{
    complete_role_sign_in, ChooserMode, PortalRole, RoleChooser, RoleSignInError,
};

/// The warm hero beside every sign-up panel.
#[component]
fn SignupLayout(children: Element) -> Element {
    rsx! {
        div { class: "auth-composite motion-page",
            section { class: "auth-hero-visual",
                design_system::AuthHero {}
                div { class: "auth-hero-copy",
                    div { class: "auth-hero-brand",
                        // mark.svg is a dark emblem with a cream "A" — reads cleanly on the warm canvas
                        img {
                            class: "auth-hero-mark",
                            src: "/assets/brand/aulalite-mark.svg",
                            alt: "AulaLite",
                        }
                        // serif wordmark drawn in CSS — dark green with a gold "Lite" on the cream stage
                        span { class: "auth-hero-wordmark", "Aula", span { class: "gold", "Lite" } }
                    }
                    p { class: "auth-hero-kicker", "Join your academy" }
                    h2 { "Your organization, your classes." }
                    p { "Start your own academy, or sign up with the email address your organization invited. Your courses and live classes appear as soon as you sign in." }
                    div { class: "auth-hero-meta",
                        span { strong { "Your own academy" } " or by invitation" }
                        span { strong { "Live rooms" } " in every course" }
                    }
                }
            }
            div { class: "auth-panel-stack", {children} }
        }
    }
}

/// `/signup` — choose the role you are signing up for.
#[component]
pub fn Signup() -> Element {
    rsx! {
        SignupLayout { RoleChooser { mode: ChooserMode::Signup } }
    }
}

/// `/signup/:role` — create login credentials, then confirm the role on the
/// server. Signing up never creates an organization: access comes from the
/// organization's invitation for this email.
#[component]
pub fn SignupAs(role: String) -> Element {
    let nav = use_navigator();
    let mut api_signal = use_context::<Signal<ApiContext>>();
    let mut user_signal = use_context::<UserContextSignal>();
    let mut provisioning_error = use_signal(|| None::<String>);
    let portal = PortalRole::from_slug(&role);

    let on_success = move |token: String| {
        let Some(portal) = portal else {
            return;
        };
        provisioning_error.set(None);
        #[cfg(target_arch = "wasm32")]
        let base_url = api::web_api_base_url();
        #[cfg(not(target_arch = "wasm32"))]
        let base_url = api::native_api_base_url();
        api_signal.set(ApiContext {
            base_url,
            id_token: token,
        });
        let api_ctx = api_signal.read().clone();
        spawn(async move {
            match complete_role_sign_in(&api_ctx, portal).await {
                Ok(user) => {
                    let destination = if matches!(
                        user.tenant_role,
                        Some(core_types::TenantRole::OrgOwner | core_types::TenantRole::OrgAdmin)
                    ) {
                        Route::Onboarding {}
                    } else {
                        // Invitation-based signups join the academy they were
                        // invited to and must not be sent through owner setup.
                        Route::Dashboard {}
                    };
                    user_signal.set(Some(user));
                    nav.push(destination);
                }
                Err(RoleSignInError::Mismatch(message)) => {
                    api_signal.set(crate::routes::signed_out_api_context());
                    provisioning_error.set(Some(message));
                }
                Err(RoleSignInError::Api(err)) => {
                    provisioning_error.set(Some(provisioning_failure_message(&err)));
                }
            }
        });
    };

    let Some(portal) = portal else {
        nav.replace(Route::Signup {});
        return rsx! { p { "Redirecting…" } };
    };
    let notice = signup_notice(portal);

    rsx! {
        SignupLayout {
            features_auth::Signup {
                on_success: on_success,
                kicker: format!("{} account", portal.label()),
                title: format!("Create your {} account", portal.label().to_lowercase()),
                subtitle: notice.to_string(),
            }
            if let Some(message) = provisioning_error.read().as_ref() {
                div { class: "ds-form-error", role: "alert",
                    p { "{message}" }
                    a { class: "auth-link", href: "/login/{portal.slug()}", "Go to sign in" }
                }
            }
            a { class: "auth-link", href: "/signup", "← Choose a different role" }
        }
    }
}

fn provisioning_failure_message(err: &api::ApiError) -> String {
    let detail = err.to_string();
    if detail.contains("email_verification_required") {
        "Verify your email using the link we sent. Keep this page open; setup will continue automatically after verification. If you already closed it, verify first and then sign in."
            .into()
    } else if detail.contains("email_required") {
        "Firebase did not provide an email address for this account. Use an email-based account or contact support."
            .into()
    } else {
        "We created your sign-in, but could not finish setting up your access. Please try signing in again; if the problem continues, contact your organization."
            .into()
    }
}

/// The note under the sign-up form for each portal.
pub(crate) fn signup_notice(portal: PortalRole) -> &'static str {
    match portal {
        PortalRole::Organization => {
            "Create your account to start your own academy: it is set up for you when you first sign in, with a 14-day trial. If your organization is already registered with your email address, use that email to manage it."
        }
        PortalRole::Teacher => {
            "Use the email address your organization invited as a teacher."
        }
        PortalRole::Student => {
            "Use the email address your organization invited. Your enrollment number and courses appear after you sign in."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::provisioning_failure_message;
    use features_courses::api::ApiError;

    #[test]
    fn organization_signup_notice_offers_a_self_service_academy() {
        let notice = super::signup_notice(crate::routes::portal_role::PortalRole::Organization);
        assert!(notice.contains("your own academy"), "{notice}");
        assert!(notice.contains("14-day trial"), "{notice}");
        assert!(!notice.contains("registered by invitation"), "{notice}");
    }

    #[test]
    fn verification_failure_has_an_actionable_message() {
        let message = provisioning_failure_message(&ApiError::Status(
            401,
            r#"{"error":"email_verification_required"}"#.into(),
        ));
        assert!(message.contains("Verify your email"));
        assert!(message.contains("sign in"));
    }
}
