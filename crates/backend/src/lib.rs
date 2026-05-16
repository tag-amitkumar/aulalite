// crates/backend/src/lib.rs
pub mod auth;
pub mod context;
pub mod db;
pub mod error;
pub mod handlers;
pub mod services;
pub mod storage;
pub mod trace_scrub;

use std::sync::Arc;

use axum::{middleware, routing::get, Router};
use sqlx::PgPool;

use crate::auth::local_login::LocalLoginConfig;
use crate::auth::middleware::{require_auth, AuthState};
use crate::auth::verify::Verifier;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub verifier: Arc<Verifier>,
    pub email_link_sender: Arc<dyn crate::services::invitations::EmailLinkSender>,
    pub app_origin: String,
    pub storage: Arc<dyn crate::storage::S3Client>,
    pub bucket_name: String,
    pub mediamtx: Arc<dyn crate::services::mediamtx::MediaMtxClient>,
    pub jwt_signer: Arc<crate::services::mediamtx::JwtSigner>,
    pub mediamtx_public_webrtc_url: String,
    pub mediamtx_public_hls_url: String,
    pub live_room: Arc<dyn crate::services::live_room::LiveRoomBroker>,
    pub recorder: Arc<dyn crate::services::recording::RecorderTool>,
    pub recordings_dir: String,
    pub local_login: LocalLoginConfig,
}

pub fn router(state: AppState) -> Router {
    let auth_state = AuthState {
        pool: state.pool.clone(),
        verifier: state.verifier.clone(),
        local_login: state.local_login.clone(),
    };

    let public = Router::new()
        .route("/healthz", get(handlers::health::healthz))
        .merge(handlers::dev_login::routes(
            handlers::dev_login::DevLoginState {
                pool: state.pool.clone(),
                config: state.local_login.clone(),
            },
        ))
        .merge(handlers::dev_seed::routes(
            handlers::dev_seed::DevSeedState {
                pool: state.pool.clone(),
                config: state.local_login.clone(),
                enabled: env_bool("LOCAL_AUDIT_SEED_ENABLED"),
            },
        ));
    let authed = Router::new()
        .route("/v1/me", get(handlers::me::me))
        .route(
            "/v1/me/courses",
            axum::routing::get(handlers::me::my_courses),
        )
        .route(
            "/v1/me/schedule",
            axum::routing::get(handlers::me::my_schedule),
        )
        .merge(handlers::courses::routes())
        .merge(handlers::modules::routes())
        .merge(handlers::lessons::routes())
        .merge(handlers::assignments::routes())
        .merge(handlers::submissions::routes())
        .merge(handlers::enrollments::routes())
        .merge(handlers::enrollments::invitation_routes())
        .merge(handlers::live_sessions::routes())
        .merge(handlers::live_sessions::live_room_routes())
        .merge(handlers::uploads::routes())
        .merge(handlers::file_assets::routes())
        .layer(middleware::from_fn_with_state(auth_state, require_auth))
        .with_state(state.clone());

    let mediamtx_callbacks = Router::new()
        .route(
            "/v1/mediamtx/auth/publish",
            axum::routing::post(handlers::live_sessions::mediamtx_auth_publish_pub),
        )
        .route(
            "/v1/mediamtx/jwks",
            axum::routing::get(handlers::live_sessions::mediamtx_jwks),
        )
        .with_state(state.clone());

    Router::new()
        .merge(public)
        .merge(authed)
        .merge(mediamtx_callbacks)
}

pub fn router_for_tests() -> Router {
    Router::new().route("/healthz", get(handlers::health::healthz))
}

fn env_bool(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}
