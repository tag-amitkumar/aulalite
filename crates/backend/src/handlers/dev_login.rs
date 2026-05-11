use axum::extract::State;
use axum::routing::{get, post};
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

#[derive(Serialize)]
struct DevLoginConfigResponse {
    enabled: bool,
    profiles: Vec<DevLoginProfileResponse>,
}

#[derive(Serialize)]
struct DevLoginProfileResponse {
    name: String,
    email: String,
    display_name: String,
}

#[derive(Deserialize)]
struct DevLoginRequest {
    profile: Option<String>,
}

#[derive(Serialize)]
struct DevLoginResponse {
    id_token: String,
}

pub fn routes(state: DevLoginState) -> Router {
    Router::new()
        .route("/v1/dev/login/config", get(config))
        .route("/v1/dev/login", post(login))
        .with_state(state)
}

async fn config(State(state): State<DevLoginState>) -> Json<DevLoginConfigResponse> {
    let enabled = state.config.is_enabled();
    Json(DevLoginConfigResponse {
        enabled,
        profiles: state
            .config
            .public_profiles()
            .into_iter()
            .map(|profile| DevLoginProfileResponse {
                name: profile.name,
                email: profile.email,
                display_name: profile.display_name,
            })
            .collect(),
    })
}

async fn login(
    State(state): State<DevLoginState>,
    body: Option<Json<DevLoginRequest>>,
) -> Result<Json<DevLoginResponse>, ApiError> {
    if !state.config.is_enabled() {
        return Err(ApiError::Forbidden);
    }

    let requested_profile = body.and_then(|Json(body)| body.profile);
    let profile = requested_profile
        .as_deref()
        .and_then(|name| state.config.profile(name))
        .or_else(|| state.config.default_profile())
        .ok_or(ApiError::Forbidden)?;
    let claims = profile.claims();
    let token = profile.token.clone();

    ensure_user(&state.pool, &claims)
        .await
        .map_err(|err| ApiError::Internal(format!("local user provisioning failed: {err}")))?;

    Ok(Json(DevLoginResponse { id_token: token }))
}
