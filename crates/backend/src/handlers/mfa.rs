// crates/backend/src/handlers/mfa.rs
//! Self-service TOTP MFA enrollment for the signed-in user. All routes live
//! INSIDE the `require_auth` layer and act ONLY on the caller (`ctx.user_id`).
//!
//! Routes (authed router):
//!   * GET  /v1/me/mfa            — current enrollment status (enabled?)
//!   * POST /v1/me/mfa/enroll     — begin: returns base32 secret + otpauth URI
//!   * POST /v1/me/mfa/verify     — confirm a 6-digit code; enables MFA and
//!                                  returns the one-time recovery codes
//!   * POST /v1/me/mfa/disable    — turn MFA off (delete enrollment)
//!
//! Secrets never leave the server except (a) the base32 secret + otpauth URI at
//! enroll time so the user can add it to an authenticator app, and (b) the
//! plaintext recovery codes exactly ONCE at verify time. The DB stores the raw
//! secret bytes and only SHA-256 hashes of the recovery codes.
use axum::extract::{Extension, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::totp;
use crate::AppState;

/// Issuer label shown in authenticator apps. Static product name.
const ISSUER: &str = "AulaLite";
/// How many one-time recovery codes to mint at verify time.
const RECOVERY_CODE_COUNT: usize = 10;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/me/mfa", routing::get(status))
        .route("/v1/me/mfa/enroll", routing::post(enroll))
        .route("/v1/me/mfa/verify", routing::post(verify))
        .route("/v1/me/mfa/disable", routing::post(disable))
}

#[derive(Serialize)]
pub struct MfaStatus {
    pub enabled: bool,
    /// True when a secret has been generated but not yet verified.
    pub pending: bool,
}

#[derive(Serialize)]
pub struct EnrollResponse {
    /// Base32 (no padding) secret the user can type into an app manually.
    pub secret_base32: String,
    /// `otpauth://totp/...` URI; render as a QR code or a copyable link.
    pub otpauth_uri: String,
}

#[derive(Deserialize)]
pub struct VerifyRequest {
    pub code: String,
}

#[derive(Serialize)]
pub struct VerifyResponse {
    pub enabled: bool,
    /// One-time recovery codes — shown EXACTLY once. Store them safely.
    pub recovery_codes: Vec<String>,
}

#[derive(Serialize)]
pub struct DisableResponse {
    pub disabled: bool,
}

async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MfaStatus>, ApiError> {
    let row = db::mfa::get(&s.pool, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (enabled, pending) = match row {
        Some(m) => (m.enabled, !m.enabled),
        None => (false, false),
    };
    Ok(Json(MfaStatus { enabled, pending }))
}

async fn enroll(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<EnrollResponse>, ApiError> {
    // Re-enrolling while already enabled would silently rotate the secret and
    // lock the user's existing app out. Require an explicit disable first.
    if let Some(existing) = db::mfa::get(&s.pool, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        if existing.enabled {
            return Err(ApiError::Conflict("mfa_already_enabled".into()));
        }
    }

    let secret = totp::generate_secret();
    db::mfa::start_enrollment(&s.pool, ctx.user_id, &secret)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let secret_base32 = totp::base32_encode(&secret);
    let otpauth_uri = totp::otpauth_uri(&secret_base32, ISSUER, &ctx.email);

    Ok(Json(EnrollResponse {
        secret_base32,
        otpauth_uri,
    }))
}

async fn verify(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<VerifyRequest>,
) -> Result<Json<VerifyResponse>, ApiError> {
    let row = db::mfa::get(&s.pool, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("not_enrolled".into()))?;

    if row.enabled {
        return Err(ApiError::Conflict("mfa_already_enabled".into()));
    }

    if !totp::verify(&row.secret, body.code.trim()) {
        return Err(ApiError::BadRequest("invalid_code".into()));
    }

    // Mint plaintext recovery codes; persist only their hashes.
    let plaintext: Vec<String> = (0..RECOVERY_CODE_COUNT).map(|_| recovery_code()).collect();
    let hashes: Vec<String> = plaintext
        .iter()
        .map(|c| db::api_keys::hash_secret(c))
        .collect();

    let activated = db::mfa::confirm_enrollment(&s.pool, ctx.user_id, &hashes)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !activated {
        // Lost the race to a concurrent verify/disable.
        return Err(ApiError::Conflict("mfa_state_changed".into()));
    }

    Ok(Json(VerifyResponse {
        enabled: true,
        recovery_codes: plaintext,
    }))
}

async fn disable(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<DisableResponse>, ApiError> {
    let disabled = db::mfa::disable(&s.pool, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(DisableResponse { disabled }))
}

/// A human-readable one-time recovery code: two 5-char crockford-ish groups,
/// e.g. `q7m2x-9pk4d`. ~50 bits of entropy from the CSPRNG.
fn recovery_code() -> String {
    use rand::Rng;
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789"; // no 0/o/1/i/l
    let mut rng = rand::thread_rng();
    let pick = |rng: &mut rand::rngs::ThreadRng| {
        (0..5)
            .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
            .collect::<String>()
    };
    format!("{}-{}", pick(&mut rng), pick(&mut rng))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_code_shape() {
        let c = recovery_code();
        assert_eq!(c.len(), 11); // 5 + '-' + 5
        let parts: Vec<&str> = c.split('-').collect();
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|p| p.len() == 5));
        assert!(c.chars().all(|ch| ch == '-' || ch.is_ascii_alphanumeric()));
    }

    #[test]
    fn recovery_codes_are_distinct() {
        let a = recovery_code();
        let b = recovery_code();
        assert_ne!(a, b);
    }
}
