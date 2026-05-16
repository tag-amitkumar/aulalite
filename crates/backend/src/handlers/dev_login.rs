use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth::jit_provision::ensure_user;
use crate::auth::local_login::LocalLoginConfig;
use crate::error::ApiError;

#[derive(Clone)]
pub struct DevLoginState {
    pub pool: PgPool,
    pub config: LocalLoginConfig,
}

#[derive(Deserialize)]
struct LocalLoginRequest {
    email: Option<String>,
    password: Option<String>,
}

#[derive(Serialize)]
struct LocalLoginResponse {
    id_token: String,
}

pub fn routes(state: DevLoginState) -> Router {
    Router::new()
        .route("/v1/auth/local-login", post(local_login))
        .with_state(state)
}

async fn local_login(
    State(state): State<DevLoginState>,
    Json(body): Json<LocalLoginRequest>,
) -> Result<Json<LocalLoginResponse>, ApiError> {
    if !state.config.is_enabled() {
        return Err(ApiError::Forbidden);
    }
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::BadRequest("email is required".into()))?;
    let password = body
        .password
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::BadRequest("password is required".into()))?;

    let profile = state
        .config
        .profile_for_email_password(email, password)
        .ok_or_else(|| ApiError::Unauthorized("invalid credentials".into()))?;

    ensure_user(&state.pool, &profile.claims())
        .await
        .map_err(|err| ApiError::Internal(format!("local user provisioning failed: {err}")))?;

    Ok(Json(LocalLoginResponse {
        id_token: profile.token.clone(),
    }))
}
