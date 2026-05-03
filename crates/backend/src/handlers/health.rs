// crates/backend/src/handlers/health.rs
pub async fn healthz() -> &'static str {
    "ok"
}
