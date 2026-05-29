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

pub async fn fetch_course<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<CourseRow>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, CourseRow>(
        "SELECT id, tenant_id, slug, title, description, status, visibility,
                cover_asset_id, owner_user_id, created_at, updated_at
           FROM courses
          WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(executor)
    .await
}

pub async fn list_for_caller(
    pool: &PgPool,
    user_id: Uuid,
    is_org_admin: bool,
) -> sqlx::Result<Vec<CourseRow>> {
    // Runs the membership lookup + main query inside a single tx so the
    // RLS GUCs we set apply to both. Required when the backend connects as
    // a non-superuser role (see migration 20260517000020).
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    let Some(tenant_id) = active_tenant_for_user_tx(&mut *tx, user_id).await? else {
        return Ok(Vec::new());
    };
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let rows = if is_org_admin {
        sqlx::query_as::<_, CourseRow>(
            "SELECT id, tenant_id, slug, title, description, status, visibility,
                    cover_asset_id, owner_user_id, created_at, updated_at
               FROM courses
              WHERE tenant_id = $1
              ORDER BY created_at DESC",
        )
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, CourseRow>(
            "SELECT c.id, c.tenant_id, c.slug, c.title, c.description, c.status,
                    c.visibility, c.cover_asset_id, c.owner_user_id, c.created_at, c.updated_at
               FROM courses c
               LEFT JOIN course_memberships cm
                ON cm.course_id = c.id
                AND cm.user_id = $1
                AND cm.status = 'active'
              WHERE c.tenant_id = $2
                AND (c.owner_user_id = $1 OR cm.user_id IS NOT NULL)
              ORDER BY c.created_at DESC",
        )
        .bind(user_id)
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?
    };
    Ok(rows)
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

pub async fn delete_course(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> sqlx::Result<bool> {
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
    // Single tx so RLS GUCs apply to both lookups.
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    let Some(active_tenant_id) = active_tenant_for_user_tx(&mut *tx, user_id).await? else {
        return Ok(false);
    };
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(active_tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let course: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT tenant_id, owner_user_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((course_tenant_id, owner_user_id)) = course else {
        return Ok(false);
    };
    if course_tenant_id != active_tenant_id {
        return Ok(false);
    }
    if is_org_admin {
        return Ok(true);
    }
    Ok(owner_user_id == user_id)
}

/// Broader than `caller_can_admin_course`: returns true if the user is an
/// org_admin, OR the course owner, OR has an ACTIVE row in `course_memberships`
/// for that course with role in ('teacher','ta'). Used to authorize
/// course-scoped staff actions (assignments, grading) so that a tenant-wide
/// teacher/TA cannot act on courses they are neither assigned to nor own.
pub async fn caller_can_staff_course(
    pool: &PgPool,
    course_id: Uuid,
    user_id: Uuid,
    is_org_admin: bool,
) -> sqlx::Result<bool> {
    // Single tx so RLS GUCs apply to both lookups.
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    let Some(active_tenant_id) = active_tenant_for_user_tx(&mut *tx, user_id).await? else {
        return Ok(false);
    };
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(active_tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let course: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT tenant_id, owner_user_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((course_tenant_id, owner_user_id)) = course else {
        return Ok(false);
    };
    if course_tenant_id != active_tenant_id {
        return Ok(false);
    }
    if is_org_admin || owner_user_id == user_id {
        return Ok(true);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM course_memberships
          WHERE course_id = $1
            AND user_id = $2
            AND tenant_id = $3
            AND status = 'active'
            AND role IN ('teacher','ta')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(active_tenant_id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(count > 0)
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
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    let Some(active_tenant_id) = active_tenant_for_user_tx(&mut *tx, user_id).await? else {
        return Ok(false);
    };
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(active_tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM course_memberships
          WHERE course_id = $1
            AND user_id = $2
            AND tenant_id = $3
            AND status = 'active'",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(active_tenant_id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(count > 0)
}

/// Tx-bound variant. Callers running inside a transaction (with
/// `app.user_id` already set on the same connection) reuse the connection
/// so the GUC applies; this is the only variant now that all callers run
/// inside a tx for RLS coherence.
async fn active_tenant_for_user_tx(
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT tenant_id
           FROM tenant_memberships
          WHERE user_id = $1 AND status = 'active'
          ORDER BY joined_at ASC
          LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await
}

/// Allowed status transitions: draft → published → archived. Never backward.
pub fn is_valid_status_transition(from: &str, to: &str) -> bool {
    match (from, to) {
        ("draft", "draft") | ("published", "published") | ("archived", "archived") => true,
        ("draft", "published") | ("published", "archived") | ("draft", "archived") => true,
        _ => false,
    }
}
