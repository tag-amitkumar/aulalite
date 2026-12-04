//! Short-lived HS256 sessions minted from a valid invite token (token-accept
//! sign-in). They mirror the SSO session JWTs in `services::oidc` but use a
//! dedicated secret (`INVITE_SESSION_SECRET`) and their own issuer/audience,
//! so neither kind of session verifies as the other.

use crate::auth::identity::IdentityScope;
use crate::auth::verify::FirebaseClaims;
use crate::services::oidc::{OidcError, VerifiedSession};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

pub const INVITE_SESSION_ISS: &str = "aulalite-invite-session";
pub const INVITE_SESSION_AUD: &str = "aulalite-invite-session";
/// Long enough to accept the invite and set up a durable login; no longer.
pub const INVITE_SESSION_TTL_SECS: i64 = 15 * 60;

#[derive(Debug, Serialize, Deserialize)]
struct InviteSessionClaims {
    sub: String,
    email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    aud: String,
    iss: String,
    exp: i64,
    iat: i64,
}

/// The HS256 secret for invite sessions (`INVITE_SESSION_SECRET`, trimmed).
/// `None` when unset or blank: token-accept is then unavailable.
pub fn invite_session_secret_from_env() -> Option<String> {
    std::env::var("INVITE_SESSION_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Deterministic global synthetic uid for an invitee:
/// `invite-<sha256(trimmed, lowercased email)>`.
pub fn invite_firebase_uid(email: &str) -> String {
    let normalized = email.trim().to_lowercase();
    format!(
        "invite-{}",
        crate::services::invite_token::hash_invite_token(&normalized)
    )
}

/// Mint a 15-minute invite session for `email` (subject = its synthetic uid).
pub fn mint_invite_session(
    secret: &str,
    email: &str,
    name: Option<&str>,
) -> Result<String, OidcError> {
    mint_invite_session_at(secret, email, name, chrono::Utc::now().timestamp())
}

fn mint_invite_session_at(
    secret: &str,
    email: &str,
    name: Option<&str>,
    now: i64,
) -> Result<String, OidcError> {
    let claims = InviteSessionClaims {
        sub: invite_firebase_uid(email),
        email: email.to_string(),
        name: name.map(str::to_string),
        aud: INVITE_SESSION_AUD.to_string(),
        iss: INVITE_SESSION_ISS.to_string(),
        exp: now + INVITE_SESSION_TTL_SECS,
        iat: now,
    };
    jsonwebtoken::encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| OidcError::Session(e.to_string()))
}

/// Verify an invite session (signature, issuer, audience, expiry). The
/// result reads like a verified Firebase token for a Global identity without
/// MFA. `None` on any failure so the middleware can reject the request.
pub fn verify_invite_session(secret: &str, token: &str) -> Option<VerifiedSession> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_issuer(&[INVITE_SESSION_ISS]);
    validation.set_audience(&[INVITE_SESSION_AUD]);
    let c = jsonwebtoken::decode::<InviteSessionClaims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .ok()?
    .claims;
    Some(VerifiedSession {
        identity_scope: IdentityScope::Global,
        mfa_verified: false,
        claims: FirebaseClaims {
            sub: c.sub,
            email: Some(c.email),
            email_verified: Some(true),
            name: c.name,
            picture: None,
            aud: c.aud,
            iss: c.iss,
            exp: c.exp,
            iat: c.iat,
            auth_time: Some(c.iat),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::identity::IdentityScope;

    #[test]
    fn mint_then_verify_round_trips() {
        let token =
            mint_invite_session("s3cret", "New.Student@Example.test", Some("Asha")).unwrap();
        let s = verify_invite_session("s3cret", &token).expect("verifies");
        assert_eq!(s.claims.email.as_deref(), Some("New.Student@Example.test"));
        assert_eq!(s.claims.email_verified, Some(true));
        assert_eq!(
            s.claims.sub,
            invite_firebase_uid("new.student@example.test")
        );
        assert_eq!(s.claims.name.as_deref(), Some("Asha"));
        assert_eq!(s.claims.iss, INVITE_SESSION_ISS);
        assert_eq!(s.claims.aud, INVITE_SESSION_AUD);
        assert!(matches!(s.identity_scope, IdentityScope::Global));
        assert!(!s.mfa_verified);
        let ttl = s.claims.exp - s.claims.iat;
        assert_eq!(ttl, INVITE_SESSION_TTL_SECS);
        assert_eq!(INVITE_SESSION_TTL_SECS, 15 * 60);
    }

    #[test]
    fn verify_rejects_wrong_secret() {
        let token = mint_invite_session("right", "e@x.test", None).unwrap();
        assert!(verify_invite_session("wrong", &token).is_none());
    }

    #[test]
    fn verify_rejects_expired() {
        let past = chrono::Utc::now().timestamp() - 2 * 60 * 60;
        let token = mint_invite_session_at("s", "e@x.test", None, past).unwrap();
        assert!(verify_invite_session("s", &token).is_none());
    }

    #[test]
    fn sso_and_invite_sessions_do_not_cross_verify() {
        let sso = crate::services::oidc::mint_session_token(
            "same",
            "uid",
            "e@x.test",
            None,
            IdentityScope::Global,
            false,
        )
        .unwrap();
        assert!(verify_invite_session("same", &sso).is_none());
        let invite = mint_invite_session("same", "e@x.test", None).unwrap();
        assert!(crate::services::oidc::verify_session_token("same", &invite).is_none());
    }

    #[test]
    fn uid_is_deterministic_and_email_cased() {
        let a = invite_firebase_uid("Person@Example.test");
        assert_eq!(a, invite_firebase_uid("person@example.test"));
        assert_eq!(a, invite_firebase_uid("  PERSON@example.TEST "));
        assert_ne!(a, invite_firebase_uid("other@example.test"));
        assert!(a.starts_with("invite-"));
        assert_eq!(a.len(), "invite-".len() + 64);
    }
}
