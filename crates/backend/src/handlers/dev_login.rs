use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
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
    email: Option<String>,
    display_name: Option<String>,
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
        email: enabled.then(|| state.config.email.clone()),
        display_name: enabled.then(|| state.config.display_name.clone()),
    })
}

async fn login(State(state): State<DevLoginState>) -> Result<Json<DevLoginResponse>, ApiError> {
    if !state.config.is_enabled() {
        return Err(ApiError::Forbidden);
    }

    let claims = state.config.claims();
    ensure_user(&state.pool, &claims)
        .await
        .map_err(|err| ApiError::Internal(format!("local user provisioning failed: {err}")))?;

    Ok(Json(DevLoginResponse {
        id_token: state.config.token,
    }))
}
