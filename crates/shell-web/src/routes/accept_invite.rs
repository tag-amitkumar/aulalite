// crates/shell-web/src/routes/accept_invite.rs
//
// Two ways to arrive here:
// * already signed in (Firebase email-link invitations, `INVITE_TOKEN_ACCEPT`
//   off): accept the course invitation by its token, as before;
// * signed out, from an app-composed invite email (token-accept): exchange
//   the token for a short-lived invite session, accept under it, then have
//   the person create the password they will sign in with from now on, and
//   relink the invite identity to that Firebase account (claim-identity).
use dioxus::prelude::*;
use features_courses::accept_invite::{AcceptInvite as AcceptInviteView, AcceptState};
use features_courses::api::{self, ApiContext, ApiError};

use crate::contexts::{UserContext, UserContextSignal};
use crate::routes::use_api;

/// A temporary invite identity (token-accept) rather than a real login.
fn is_invite_identity(firebase_uid: &str) -> bool {
    firebase_uid.starts_with("invite-")
}

fn accept_session_failure(error: &ApiError) -> String {
    match error {
        ApiError::Status(404, _) => "This invitation link has expired or was already used. If you already accepted it, sign in; otherwise ask for a new invitation.".into(),
        ApiError::Status(503, _) => "Invitation sign-in isn’t available right now. Please try again later.".into(),
        ApiError::Status(429, _) => "Too many attempts. Wait a minute and try again.".into(),
        other => format!("We couldn’t open this invitation ({other})."),
    }
}

fn claim_failure(error: &ApiError) -> String {
    match error {
        ApiError::Status(409, _) => {
            "That login is already linked to another AulaLite account. Sign in with it instead."
                .into()
        }
        ApiError::Status(400 | 401, _) => {
            "We couldn’t confirm that email address. Please try again.".into()
        }
        other => format!("We couldn’t finish setting up your login ({other})."),
    }
}

/// Keep the invite session where the bootstrap reads it, so a reload during
/// password setup keeps the person signed in (it expires in 15 minutes).
fn remember_session(token: &str) {
    #[cfg(target_arch = "wasm32")]
    platform_bridge::web::persist_local_token(token);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = token;
}

fn forget_session() {
    #[cfg(target_arch = "wasm32")]
    platform_bridge::web::clear_local_token();
}

async fn create_firebase_login(email: &str, password: &str) -> Result<String, String> {
    use platform_bridge::PlatformBridge;
    #[cfg(target_arch = "wasm32")]
    let bridge = platform_bridge::web::WebBridge;
    #[cfg(not(target_arch = "wasm32"))]
    let bridge = platform_bridge::native::NativeBridge;
    bridge
        .sign_up_email_password(email, password)
        .await
        .map_err(|e| e.to_string())
}

#[component]
pub fn AcceptInvite(token: String) -> Element {
    let api = use_api();
    let api_signal = try_use_context::<Signal<ApiContext>>();
    let user_signal = try_use_context::<UserContextSignal>();
    let mut state = use_signal(|| AcceptState::Loading);
    // The invite-session API context used for the claim, and the course to
    // land on afterwards.
    let mut invite_ctx = use_signal(|| Option::<ApiContext>::None);
    let mut course_slug = use_signal(|| Option::<String>::None);

    let token_for_effect = token.clone();
    use_future(move || {
        let api = api.clone();
        let token = token_for_effect.clone();
        async move {
            if !api.id_token.is_empty() {
                // Back from a reload while still on a temporary invite
                // identity: go straight to password setup.
                if let Ok(me) = api::get_me(&api).await {
                    if is_invite_identity(&me.firebase_uid) {
                        invite_ctx.set(Some(api.clone()));
                        state.set(AcceptState::ClaimPrompt {
                            email: me.email,
                            course_title: None,
                            busy: false,
                            error: None,
                        });
                        return;
                    }
                }
                // Signed in with a real login: accept the course invitation.
                let redeemed = match api::accept_invitation(&api, &token).await {
                    Ok(r) => r,
                    Err(e) => {
                        state.set(AcceptState::Failure {
                            reason: format!("{e}"),
                        });
                        return;
                    }
                };
                let slug = match api::list_my_courses(&api).await {
                    Ok(courses) => courses
                        .iter()
                        .find(|c| c.course_id == redeemed.course_id)
                        .map(|c| c.slug.clone())
                        .unwrap_or_default(),
                    Err(_) => String::new(),
                };
                state.set(AcceptState::Success {
                    course_title: redeemed.course_title,
                    course_slug: slug,
                });
                return;
            }

            // Signed out: token-accept.
            let session = match api::accept_invite_session(&api, &token).await {
                Ok(s) => s,
                Err(e) => {
                    state.set(AcceptState::Failure {
                        reason: accept_session_failure(&e),
                    });
                    return;
                }
            };
            if session.already_registered {
                state.set(AcceptState::AlreadyRegistered {
                    email: session.email,
                });
                return;
            }
            let Some(session_token) = session.session_token else {
                state.set(AcceptState::Failure {
                    reason: "We couldn’t open this invitation. Please try the link again.".into(),
                });
                return;
            };
            state.set(AcceptState::Establishing);
            remember_session(&session_token);
            let ctx = ApiContext {
                base_url: api.base_url.clone(),
                id_token: session_token,
            };

            // Course invitations are accepted by token. Member and parent
            // invitations are accepted by verified email when this first
            // authenticated request provisions the account.
            let course_title = if session.invite_kind == "course" {
                match api::accept_invitation(&ctx, &token).await {
                    Ok(redeemed) => {
                        if let Ok(courses) = api::list_my_courses(&ctx).await {
                            course_slug.set(
                                courses
                                    .iter()
                                    .find(|c| c.course_id == redeemed.course_id)
                                    .map(|c| c.slug.clone()),
                            );
                        }
                        Some(redeemed.course_title)
                    }
                    Err(e) => {
                        forget_session();
                        state.set(AcceptState::Failure {
                            reason: format!("{e}"),
                        });
                        return;
                    }
                }
            } else {
                if let Err(e) = api::get_me(&ctx).await {
                    forget_session();
                    state.set(AcceptState::Failure {
                        reason: format!("{e}"),
                    });
                    return;
                }
                None
            };

            invite_ctx.set(Some(ctx));
            state.set(AcceptState::ClaimPrompt {
                email: session.email,
                course_title,
                busy: false,
                error: None,
            });
        }
    });

    let on_claim = move |password: String| {
        let AcceptState::ClaimPrompt {
            email,
            course_title,
            ..
        } = state.read().clone()
        else {
            return;
        };
        let Some(ctx) = invite_ctx.read().clone() else {
            return;
        };
        state.set(AcceptState::ClaimPrompt {
            email: email.clone(),
            course_title: course_title.clone(),
            busy: true,
            error: None,
        });
        spawn(async move {
            let signup_email = email.clone();
            let retry = move |error: String| AcceptState::ClaimPrompt {
                email: email.clone(),
                course_title: course_title.clone(),
                busy: false,
                error: Some(error),
            };
            let firebase_token = match create_firebase_login(&signup_email, &password).await {
                Ok(t) => t,
                Err(e) => {
                    state.set(retry(e));
                    return;
                }
            };
            if let Err(e) = api::claim_identity(&ctx, &firebase_token).await {
                state.set(retry(claim_failure(&e)));
                return;
            }
            // From now on the person is their real Firebase account.
            forget_session();
            let real = ApiContext {
                base_url: ctx.base_url.clone(),
                id_token: firebase_token,
            };
            if let Some(mut api_signal) = api_signal {
                api_signal.set(real.clone());
            }
            if let (Some(mut user_signal), Ok(me)) = (user_signal, api::get_me(&real).await) {
                user_signal.set(Some(UserContext::from_dto(me)));
            }
            state.set(AcceptState::Done {
                course_slug: course_slug.read().clone(),
            });
        });
    };

    rsx! {
        AcceptInviteView { state: state.read().clone(), on_claim: on_claim }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_identities_are_recognised_by_uid_prefix() {
        assert!(is_invite_identity("invite-0123abcd"));
        assert!(!is_invite_identity("fbuid-xyz"));
        assert!(!is_invite_identity("enterprise-sso-abc"));
    }

    #[test]
    fn failures_have_actionable_messages() {
        assert!(
            accept_session_failure(&ApiError::Status(404, String::new()))
                .contains("ask for a new invitation")
        );
        assert!(
            accept_session_failure(&ApiError::Status(503, String::new()))
                .contains("isn’t available")
        );
        assert!(claim_failure(&ApiError::Status(409, String::new())).contains("already linked"));
    }
}
