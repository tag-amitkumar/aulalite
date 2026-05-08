// crates/backend/src/main.rs
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use backend::auth::jwks::JwksCache;
use backend::auth::verify::Verifier;
use backend::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .json()
        .init();

    let pool = backend::db::pool_from_env().await?;
    backend::db::run_migrations(&pool).await?;

    let project_id = std::env::var("FIREBASE_PROJECT_ID")?;
    let issuer = std::env::var("FIREBASE_TOKEN_ISSUER")?;
    let jwks_url = std::env::var("FIREBASE_JWKS_URL")?;
    let jwks = JwksCache::new(jwks_url, Duration::from_secs(3600));
    let verifier = Arc::new(Verifier::new(jwks, project_id, issuer));

    let firebase_web_api_key = std::env::var("FIREBASE_WEB_API_KEY")?;
    let app_origin = std::env::var("APP_ORIGIN")?;
    let email_link_sender: Arc<dyn backend::services::invitations::EmailLinkSender> =
        Arc::new(backend::services::invitations::FirebaseEmailLinkSender::new(
            firebase_web_api_key,
        ));

    let app = backend::router(AppState {
        pool,
        verifier,
        email_link_sender,
        app_origin,
    });
    let addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
        .parse()?;

    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "backend listening");
    axum::serve(listener, app).await?;
    Ok(())
}
