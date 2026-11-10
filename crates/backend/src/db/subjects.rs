// crates/backend/src/db/subjects.rs
//! Organization subjects (migration 20261104000093). Every function runs in
//! the caller's tenant-scoped transaction (RLS GUCs already set).

use serde::Serialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SubjectRow {
    pub id: Uuid,
    pub name: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn list(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
) -> sqlx::Result<Vec<SubjectRow>> {
    sqlx::query_as(
        "SELECT id, name, created_at FROM subjects
          WHERE tenant_id = $1
          ORDER BY lower(name), id",
    )
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await
}

/// Create the subject, or return the existing one with the same name
/// (case-insensitive) so a repeated "create" is idempotent.
pub async fn create_or_get(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    name: &str,
    created_by: Uuid,
) -> sqlx::Result<SubjectRow> {
    if let Some(existing) = sqlx::query_as::<_, SubjectRow>(
        "SELECT id, name, created_at FROM subjects
          WHERE tenant_id = $1 AND lower(name) = lower($2)",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(existing);
    }
    // A concurrent create of the same name loses the unique index race; the
    // conflict clause turns that into "return the winner".
    sqlx::query_as(
        "WITH inserted AS (
             INSERT INTO subjects (tenant_id, name, created_by)
             VALUES ($1, $2, $3)
             ON CONFLICT (tenant_id, lower(name)) DO NOTHING
             RETURNING id, name, created_at
         )
         SELECT id, name, created_at FROM inserted
         UNION ALL
         SELECT id, name, created_at FROM subjects
          WHERE tenant_id = $1 AND lower(name) = lower($2)
            AND NOT EXISTS (SELECT 1 FROM inserted)",
    )
    .bind(tenant_id)
    .bind(name)
    .bind(created_by)
    .fetch_one(&mut **tx)
    .await
}

/// Name of a subject in `tenant_id`, or None when it does not exist there.
pub async fn name_in_tenant(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    subject_id: Uuid,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT name FROM subjects WHERE id = $1 AND tenant_id = $2")
        .bind(subject_id)
        .bind(tenant_id)
        .fetch_optional(&mut **tx)
        .await
}
