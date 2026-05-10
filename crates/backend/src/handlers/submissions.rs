// crates/backend/src/handlers/submissions.rs
use axum::Router;
use crate::AppState;

pub fn routes() -> Router<AppState> { Router::new() }

#[doc(hidden)]
pub fn router_for_tests(_pool: sqlx::PgPool) -> Router { Router::new() }
