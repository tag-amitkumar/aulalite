// crates/backend/src/db/courses.rs
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CourseRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub visibility: String,
    pub cover_asset_id: Option<Uuid>,
    pub owner_user_id: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

pub async fn insert_course(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    slug: &str,
    title: &str,
    description: Option<&str>,
    owner_user_id: Uuid,
) -> sqlx::Result<CourseRow> {
    sqlx::query_as::<_, CourseRow>(
        "INSERT INTO courses
            (tenant_id, slug, title, description, owner_user_id)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, tenant_id, slug, title, description, status, visibility,
                   cover_asset_id, owner_user_id, created_at, updated_at",
    )
    .bind(tenant_id)
    .bind(slug)
    .bind(title)
    .bind(description)
    .bind(owner_user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn insert_owner_membership(
    tx: &mut Transaction<'_, Postgres>,
    course_id: Uuid,
    user_id: Uuid,
    tenant_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

pub async fn fetch_course(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<CourseRow>> {
    sqlx::query_as::<_, CourseRow>(
        "SELECT id, tenant_id, slug, title, description, status, visibility,
                cover_asset_id, owner_user_id, created_at, updated_at
           FROM courses
          WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list_for_caller(
    pool: &PgPool,
    user_id: Uuid,
    is_org_admin: bool,
) -> sqlx::Result<Vec<CourseRow>> {
    if is_org_admin {
        sqlx::query_as::<_, CourseRow>(
            "SELECT id, tenant_id, slug, title, description, status, visibility,
                    cover_asset_id, owner_user_id, created_at, updated_at
               FROM courses
              ORDER BY created_at DESC",
        )
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, CourseRow>(
            "SELECT c.id, c.tenant_id, c.slug, c.title, c.description, c.status,
                    c.visibility, c.cover_asset_id, c.owner_user_id, c.created_at, c.updated_at
               FROM courses c
               LEFT JOIN course_memberships cm
                 ON cm.course_id = c.id
                AND cm.user_id = $1
                AND cm.status = 'active'
              WHERE c.owner_user_id = $1 OR cm.user_id IS NOT NULL
              ORDER BY c.created_at DESC",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn update_course(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    title: Option<&str>,
    description: Option<&str>,
    status: Option<&str>,
    cover_asset_id: Option<Option<Uuid>>,
) -> sqlx::Result<Option<CourseRow>> {
    // The COALESCE pattern can't express "set to NULL"; so we branch on the
    // double-Option: when the caller asks to clear, we issue an explicit
    // SET cover_asset_id = NULL.
    let (set_cover, cover_value): (bool, Option<Uuid>) = match cover_asset_id {
        None => (false, None),
        Some(v) => (true, v),
    };
    if set_cover {
        sqlx::query_as::<_, CourseRow>(
            "UPDATE courses
                SET title           = COALESCE($2, title),
                    description     = COALESCE($3, description),
                    status          = COALESCE($4, status),
                    cover_asset_id  = $5,
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, slug, title, description, status, visibility,
                      cover_asset_id, owner_user_id, created_at, updated_at",
        )
        .bind(id)
        .bind(title)
        .bind(description)
        .bind(status)
        .bind(cover_value)
        .fetch_optional(&mut **tx)
        .await
    } else {
        sqlx::query_as::<_, CourseRow>(
            "UPDATE courses
                SET title           = COALESCE($2, title),
                    description     = COALESCE($3, description),
                    status          = COALESCE($4, status),
                    updated_at      = now()
              WHERE id = $1
            RETURNING id, tenant_id, slug, title, description, status, visibility,
                      cover_asset_id, owner_user_id, created_at, updated_at",
        )
        .bind(id)
        .bind(title)
        .bind(description)
        .bind(status)
        .fetch_optional(&mut **tx)
        .await
    }
}

pub async fn delete_course(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM courses WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn caller_can_admin_course(
    pool: &PgPool,
    course_id: Uuid,
    user_id: Uuid,
    is_org_admin: bool,
) -> sqlx::Result<bool> {
    if is_org_admin {
        return Ok(true);
    }
    let owner: Option<Uuid> =
        sqlx::query_scalar("SELECT owner_user_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    Ok(owner == Some(user_id))
}

pub async fn caller_can_read_course(
    pool: &PgPool,
    course_id: Uuid,
    user_id: Uuid,
    is_org_admin: bool,
) -> sqlx::Result<bool> {
    if caller_can_admin_course(pool, course_id, user_id, is_org_admin).await? {
        return Ok(true);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM course_memberships
          WHERE course_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

/// Allowed status transitions: draft → published → archived. Never backward.
pub fn is_valid_status_transition(from: &str, to: &str) -> bool {
    match (from, to) {
        ("draft", "draft") | ("published", "published") | ("archived", "archived") => true,
        ("draft", "published") | ("published", "archived") | ("draft", "archived") => true,
        _ => false,
    }
}
