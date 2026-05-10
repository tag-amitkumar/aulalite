// crates/backend/src/db/mod.rs
pub mod assignments;
pub mod audit;
pub mod course_detail;
pub mod courses;
pub mod enrollments;
pub mod file_assets;
pub mod lessons;
pub mod live_room;
pub mod live_sessions;
pub mod modules;
pub mod recordings;
pub mod submissions;

use sqlx::postgres::{PgPool, PgPoolOptions};

pub async fn pool_from_env() -> anyhow::Result<PgPool> {
    let url = std::env::var("DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await?;
    Ok(pool)
}

pub async fn run_migrations(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::migrate!("../../migrations").run(pool).await?;
    Ok(())
}
