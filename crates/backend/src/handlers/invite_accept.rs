//! `POST /v1/invitations/accept-session` — token-accept sign-in.
//!
//! UNAUTHENTICATED (mounted outside `require_auth`). Exchanges a raw invite
//! token from an emailed accept link for a short-lived invite session whose
//! verified email is the invited address. Presenting a valid, pending,
//! unexpired 256-bit token is the proof of inbox control (spec §6).
//!
//! * course → tenant → parent invitations are searched by token hash; the
//!   first pending (and, for course invites, unexpired) match wins;
//! * an email that already has a real global AulaLite account gets
//!   `{already_registered: true}` and no session — that person signs in
//!   normally and the verified-email acceptance runs (no parallel identity);
//! * anything else (unknown, expired, revoked, accepted) is a plain 404;
//! * `INVITE_SESSION_SECRET` unset → 503, token-accept unavailable.
//!
//! The token stays valid until the invitation is accepted or revoked, which
//! is what makes it single-use. Anonymous requests are throttled per IP by
//! the global rate-limit layer when `AULALITE_RATE_LIMIT=on`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::error::ApiError;

#[derive(Clone)]
pub struct InviteAcceptState {
    pub pool: PgPool,
    /// `INVITE_SESSION_SECRET`; `None` disables token-accept (503).
    pub session_secret: Option<String>,
}

/// Public router with its state baked in (merged into the unauthenticated
/// `public` router).
pub fn public_routes(state: InviteAcceptState) -> Router {
    Router::new()
        .route("/v1/invitations/accept-session", post(accept_session))
        .with_state(state)
}

pub fn router_for_tests(pool: PgPool, session_secret: Option<String>) -> Router {
    public_routes(InviteAcceptState {
        pool,
        session_secret,
    })
}

#[derive(Debug, Deserialize)]
pub struct AcceptSessionRequest {
    pub token: String,
}

/// The invited email and invitation kind (`course` | `member` | `parent`)
/// for a pending, usable invitation with this raw token. The kind tells the
/// SPA whether to call the course accept-by-token endpoint (member/parent
/// invites are accepted by the verified-email JIT instead).
async fn pending_invite(
    pool: &PgPool,
    raw: &str,
) -> Result<Option<(String, &'static str)>, ApiError> {
    let db_err = |e: sqlx::Error| ApiError::Internal(e.to_string());
    if let Some(inv) = crate::db::enrollments::lookup_invitation_bypass_rls(pool, raw)
        .await
        .map_err(db_err)?
    {
        let usable = inv.status == "pending" && inv.expires_at > chrono::Utc::now();
        return Ok(usable.then_some((inv.email, "course")));
    }
    if let Some(inv) = crate::db::member_invitations::lookup_tenant_invitation_by_token(pool, raw)
        .await
        .map_err(db_err)?
    {
        return Ok((inv.status == "pending").then_some((inv.email, "member")));
    }
    if let Some(inv) = crate::db::parent::lookup_parent_invitation_by_token(pool, raw)
        .await
        .map_err(db_err)?
    {
        return Ok((inv.status == "pending").then_some((inv.parent_email, "parent")));
    }
    Ok(None)
}

/// Whether `email` already belongs to a real (non-invite) global identity.
pub(crate) async fn has_real_global_account(pool: &PgPool, email: &str) -> Result<bool, ApiError> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM users
             WHERE lower(email::text) = lower($1)
               AND identity_kind = 'global'
               AND identity_tenant_id IS NULL
               AND deleted_at IS NULL
               AND firebase_uid NOT LIKE 'invite-%'
         )",
    )
    .bind(email)
    .fetch_one(pool)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))
}

pub async fn accept_session(
    State(state): State<InviteAcceptState>,
    Json(req): Json<AcceptSessionRequest>,
) -> Result<Response, ApiError> {
    let Some(secret) = state.session_secret.as_deref() else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "invite_accept_unavailable" })),
        )
            .into_response());
    };
    let token = req.token.trim();
    if token.is_empty() {
        return Err(ApiError::NotFound);
    }

    let (email, invite_kind) = pending_invite(&state.pool, token)
        .await?
        .ok_or(ApiError::NotFound)?;

    if has_real_global_account(&state.pool, &email).await? {
        return Ok(Json(json!({
            "already_registered": true,
            "email": email,
            "invite_kind": invite_kind,
        }))
        .into_response());
    }

    let session_token = crate::services::invite_session::mint_invite_session(secret, &email, None)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "session_token": session_token,
        "email": email,
        "invite_kind": invite_kind,
    }))
    .into_response())
}
