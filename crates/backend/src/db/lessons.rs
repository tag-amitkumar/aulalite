// crates/backend/src/db/lessons.rs
use serde::Serialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LessonRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub module_id: Uuid,
    pub r#type: String,
    pub title: String,
    pub body_md: Option<String>,
    pub video_asset_id: Option<Uuid>,
    pub live_session_id: Option<Uuid>,
    pub sort_order: i32,
}

pub async fn next_sort_order(
    tx: &mut Transaction<'_, Postgres>,
    module_id: Uuid,
) -> sqlx::Result<i32> {
    let max: Option<i32> =
        sqlx::query_scalar("SELECT MAX(sort_order) FROM lessons WHERE module_id = $1")
            .bind(module_id)
            .fetch_one(&mut **tx)
            .await?;
    Ok(max.unwrap_or(0) + 10)
}

pub async fn insert_lesson(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    module_id: Uuid,
    type_: &str,
    title: &str,
    body_md: Option<&str>,
    live_session_id: Option<Uuid>,
    sort_order: i32,
) -> sqlx::Result<LessonRow> {
    sqlx::query_as::<_, LessonRow>(
        "INSERT INTO lessons
            (tenant_id, course_id, module_id, type, title, body_md,
             live_session_id, sort_order)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         RETURNING id, tenant_id, course_id, module_id, type, title,
                   body_md, video_asset_id, live_session_id, sort_order",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(module_id)
    .bind(type_)
    .bind(title)
    .bind(body_md)
    .bind(live_session_id)
    .bind(sort_order)
    .fetch_one(&mut **tx)
    .await
}

pub async fn reorder(
    tx: &mut Transaction<'_, Postgres>,
    module_id: Uuid,
    ordered: &[Uuid],
) -> sqlx::Result<()> {
    for (idx, lesson_id) in ordered.iter().enumerate() {
        let new_order = ((idx as i32) + 1) * 10;
        sqlx::query(
            "UPDATE lessons SET sort_order = $1, updated_at = now()
              WHERE id = $2 AND module_id = $3",
        )
        .bind(new_order)
        .bind(lesson_id)
        .bind(module_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn update_lesson(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    title: Option<&str>,
    body_md: Option<&str>,
    video_asset_id: Option<Option<Uuid>>,
    live_session_id: Option<Option<Uuid>>,
) -> sqlx::Result<Option<LessonRow>> {
    let (set_video, video_value): (bool, Option<Uuid>) = match video_asset_id {
        None => (false, None),
        Some(v) => (true, v),
    };
    let (set_live, live_value): (bool, Option<Uuid>) = match live_session_id {
        None => (false, None),
        Some(v) => (true, v),
    };

    let sql = match (set_video, set_live) {
        (false, false) => {
            "UPDATE lessons
                SET title           = COALESCE($2, title),
                    body_md         = COALESCE($3, body_md),
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, course_id, module_id, type, title,
                      body_md, video_asset_id, live_session_id, sort_order"
        }
        (true, false) => {
            "UPDATE lessons
                SET title           = COALESCE($2, title),
                    body_md         = COALESCE($3, body_md),
                    video_asset_id  = $4,
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, course_id, module_id, type, title,
                      body_md, video_asset_id, live_session_id, sort_order"
        }
        (false, true) => {
            "UPDATE lessons
                SET title           = COALESCE($2, title),
                    body_md         = COALESCE($3, body_md),
                    live_session_id = $4,
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, course_id, module_id, type, title,
                      body_md, video_asset_id, live_session_id, sort_order"
        }
        (true, true) => {
            "UPDATE lessons
                SET title           = COALESCE($2, title),
                    body_md         = COALESCE($3, body_md),
                    video_asset_id  = $4,
                    live_session_id = $5,
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, course_id, module_id, type, title,
                      body_md, video_asset_id, live_session_id, sort_order"
        }
    };

    let q = sqlx::query_as::<_, LessonRow>(sql)
        .bind(id)
        .bind(title)
        .bind(body_md);
    let q = match (set_video, set_live) {
        (false, false) => q,
        (true, false) => q.bind(video_value),
        (false, true) => q.bind(live_value),
        (true, true) => q.bind(video_value).bind(live_value),
    };
    q.fetch_optional(&mut **tx).await
}

pub async fn delete_lesson(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM lessons WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
        > 0)
}

pub fn type_supported_at_1b_alpha(t: &str) -> bool {
    matches!(t, "rich_text" | "live_session" | "video" | "file_bundle")
}
