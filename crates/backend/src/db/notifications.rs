// crates/backend/src/db/notifications.rs
//! Notifications data layer: in-app notification feed, push device tokens, and
//! per-user notification preferences.
//!
//! Two RLS regimes, mirroring `db::member_invitations` + `db::billing`:
//!   * `notifications` + `device_tokens` are TENANT-SCOPED. Every read/write
//!     runs inside a tx with BOTH `app.tenant_id` and `app.user_id` GUCs set, so
//!     the strict `tenant_isolation` policy applies under the non-bypass
//!     `aulalite_app` role. Handlers additionally pass the caller's `user_id` so
//!     a caller only ever touches their OWN rows.
//!   * `notification_preferences` is GLOBAL per-user (PK = user_id, no RLS, like
//!     `users`). Access control is the handler scoping by `ctx.user_id`.
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

// ===========================================================================
// notifications
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct NotificationRow {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub link: Option<String>,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

const NOTIFICATION_COLS: &str = "id, kind, title, body, link, created_at, read_at";

/// Set both GUCs the tenant-scoped RLS policies depend on, inside `tx`.
async fn set_guc(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Persist a notification row for `user_id` in `tenant_id`. Tenant-scoped under
/// RLS.
pub async fn create_notification(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    kind: &str,
    title: &str,
    body: Option<&str>,
    link: Option<&str>,
) -> sqlx::Result<NotificationRow> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let row = sqlx::query_as::<_, NotificationRow>(sqlx::AssertSqlSafe(format!(
        "WITH ins AS (
             INSERT INTO notifications (tenant_id, user_id, kind, title, body, link)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING *
         )
         SELECT {NOTIFICATION_COLS} FROM ins"
    )))
    .bind(tenant_id)
    .bind(user_id)
    .bind(kind)
    .bind(title)
    .bind(body)
    .bind(link)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// List `user_id`'s notifications in `tenant_id`, newest first, keyset-paginated
/// by `before` (created_at). Tenant-scoped under RLS; also filtered by user_id.
pub async fn list_for_user(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    limit: i64,
    before: Option<DateTime<Utc>>,
) -> sqlx::Result<Vec<NotificationRow>> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let rows = sqlx::query_as::<_, NotificationRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {NOTIFICATION_COLS} FROM notifications
          WHERE user_id = $1
            AND ($2::timestamptz IS NULL OR created_at < $2)
          ORDER BY created_at DESC
          LIMIT $3"
    )))
    .bind(user_id)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Count `user_id`'s unread notifications in `tenant_id`.
pub async fn unread_count(pool: &PgPool, tenant_id: Uuid, user_id: Uuid) -> sqlx::Result<i64> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE user_id = $1 AND read_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(count)
}

/// Mark one notification read. Returns true if a row owned by `user_id` was
/// flipped (was previously unread), false otherwise.
pub async fn mark_read(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let res = sqlx::query(
        "UPDATE notifications SET read_at = now()
          WHERE id = $1 AND user_id = $2 AND read_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Mark all of `user_id`'s unread notifications read. Returns the count updated.
pub async fn mark_all_read(pool: &PgPool, tenant_id: Uuid, user_id: Uuid) -> sqlx::Result<i64> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let res = sqlx::query(
        "UPDATE notifications SET read_at = now()
          WHERE user_id = $1 AND read_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() as i64)
}

// ===========================================================================
// device_tokens
// ===========================================================================

/// Register (or refresh) a push device token for `user_id` in `tenant_id`.
/// `token` is globally UNIQUE: a re-register upserts in place, refreshing
/// `last_seen_at` and re-homing the token to the current (user, tenant) so a
/// shared device that switches accounts is handled cleanly.
pub async fn register_device_token(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    token: &str,
    platform: &str,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    sqlx::query(
        "INSERT INTO device_tokens (tenant_id, user_id, token, platform)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (token) DO UPDATE
            SET tenant_id = EXCLUDED.tenant_id,
                user_id = EXCLUDED.user_id,
                platform = EXCLUDED.platform,
                last_seen_at = now()",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(token)
    .bind(platform)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Remove a device token owned by `user_id` in `tenant_id`.
pub async fn remove_device_token(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    token: &str,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    sqlx::query("DELETE FROM device_tokens WHERE token = $1 AND user_id = $2")
        .bind(token)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Load `user_id`'s push device tokens in `tenant_id` (used by the `notify`
/// facade's push channel). Tenant-scoped under RLS.
pub async fn list_device_tokens(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Vec<String>> {
    let mut tx = pool.begin().await?;
    set_guc(&mut tx, tenant_id, user_id).await?;
    let tokens: Vec<String> =
        sqlx::query_scalar("SELECT token FROM device_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(tokens)
}

// ===========================================================================
// notification_preferences (global per-user, no RLS)
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow, Clone)]
pub struct PrefRow {
    pub user_id: Uuid,
    pub email_enabled: bool,
    pub push_enabled: bool,
    pub in_app_enabled: bool,
    pub updated_at: DateTime<Utc>,
}

impl PrefRow {
    /// The implicit default when no preferences row exists: all channels on.
    pub fn default_for(user_id: Uuid) -> Self {
        Self {
            user_id,
            email_enabled: true,
            push_enabled: true,
            in_app_enabled: true,
            updated_at: Utc::now(),
        }
    }
}

/// Read `user_id`'s notification preferences, defaulting all channels to true
/// when no row exists. Global table (no tenant GUC needed).
pub async fn get_preferences(pool: &PgPool, user_id: Uuid) -> sqlx::Result<PrefRow> {
    let row: Option<PrefRow> = sqlx::query_as::<_, PrefRow>(
        "SELECT user_id, email_enabled, push_enabled, in_app_enabled, updated_at
           FROM notification_preferences WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or_else(|| PrefRow::default_for(user_id)))
}

/// Upsert `user_id`'s notification preferences and return the persisted row.
/// Global table (no tenant GUC needed).
pub async fn set_preferences(
    pool: &PgPool,
    user_id: Uuid,
    email_enabled: bool,
    push_enabled: bool,
    in_app_enabled: bool,
) -> sqlx::Result<PrefRow> {
    let row = sqlx::query_as::<_, PrefRow>(
        "INSERT INTO notification_preferences
            (user_id, email_enabled, push_enabled, in_app_enabled, updated_at)
         VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (user_id) DO UPDATE
            SET email_enabled = EXCLUDED.email_enabled,
                push_enabled = EXCLUDED.push_enabled,
                in_app_enabled = EXCLUDED.in_app_enabled,
                updated_at = now()
         RETURNING user_id, email_enabled, push_enabled, in_app_enabled, updated_at",
    )
    .bind(user_id)
    .bind(email_enabled)
    .bind(push_enabled)
    .bind(in_app_enabled)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

// ===========================================================================
// helpers used by the notify facade
// ===========================================================================

/// Look up a user's email (global `users` table; no RLS). Returns None if the
/// user does not exist.
pub async fn lookup_user_email(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Option<String>> {
    let email: Option<String> = sqlx::query_scalar("SELECT email::text FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(email)
}
