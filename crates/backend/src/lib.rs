// crates/backend/src/lib.rs
pub mod auth;
pub mod context;
pub mod db;
pub mod error;
pub mod handlers;

use axum::{routing::get, Router};

pub fn router() -> Router {
    Router::new().route("/healthz", get(handlers::health::healthz))
}

pub fn router_for_tests() -> Router {
    router()
}
