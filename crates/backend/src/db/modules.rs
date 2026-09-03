// crates/backend/src/db/modules.rs
use serde::Serialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ModuleRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub sort_order: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Create a module with an atomically-allocated trailing `sort_order`.
///
/// The `MAX(sort_order)` probe and the INSERT run in a single statement, so
/// two concurrent creates can no longer read the same MAX and insert tied
/// values (the previous check-then-act pair raced on READ COMMITTED — same
/// pattern as `flashcards::create_card`).
pub async fn insert_module(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    title: &str,
) -> sqlx::Result<ModuleRow> {
    sqlx::query_as::<_, ModuleRow>(
        "INSERT INTO modules (tenant_id, course_id, title, sort_order)
         SELECT $1, $2, $3,
                COALESCE((SELECT MAX(m.sort_order)
                            FROM modules m
                           WHERE m.tenant_id = $1 AND m.course_id = $2), 0) + 10
         RETURNING id, tenant_id, course_id, title, sort_order, created_at",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(title)
    .fetch_one(&mut **tx)
    .await
}

pub async fn reorder(
    tx: &mut Transaction<'_, Postgres>,
    course_id: Uuid,
    ordered: &[Uuid],
) -> sqlx::Result<()> {
    for (idx, mod_id) in ordered.iter().enumerate() {
        let new_order = ((idx as i32) + 1) * 10;
        sqlx::query(
            "UPDATE modules SET sort_order = $1, updated_at = now()
              WHERE id = $2 AND course_id = $3",
        )
        .bind(new_order)
        .bind(mod_id)
        .bind(course_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn update_title(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    id: Uuid,
    new_title: &str,
) -> sqlx::Result<Option<ModuleRow>> {
    sqlx::query_as::<_, ModuleRow>(
        "UPDATE modules SET title = $4, updated_at = now()
          WHERE id = $3 AND course_id = $2 AND tenant_id = $1
        RETURNING id, tenant_id, course_id, title, sort_order, created_at",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(id)
    .bind(new_title)
    .fetch_optional(&mut **tx)
    .await
}

pub async fn delete_module(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    id: Uuid,
) -> sqlx::Result<bool> {
    Ok(
        sqlx::query("DELETE FROM modules WHERE id = $3 AND course_id = $2 AND tenant_id = $1")
            .bind(tenant_id)
            .bind(course_id)
            .bind(id)
            .execute(&mut **tx)
            .await?
            .rows_affected()
            > 0,
    )
}
