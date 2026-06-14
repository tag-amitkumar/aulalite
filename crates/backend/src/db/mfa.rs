// crates/backend/src/db/mfa.rs
//! Per-user TOTP multi-factor-authentication enrollment.
//!
//! One row per user in `user_mfa` (PK = `user_id`). The flow is two-phase:
//!   1. ENROLL  — generate a secret, store it `enabled = false`, return the
//!                otpauth URI + base32 secret for the authenticator app.
//!   2. VERIFY  — the user enters a current code; on success we flip
//!                `enabled = true`, stamp `verified_at`, and persist a set of
//!                one-time recovery codes (stored only as SHA-256 hashes).
//!   3. DISABLE — clears enrollment entirely (deletes the row).
//!
//! NOT tenant-scoped: MFA is a property of the global `users` account (which is
//! itself tenant-agnostic — a user may belong to several tenants), mirroring how
//! `users` rows are keyed. Access is therefore scoped to the OWNER via the
//! `app.user_id` GUC (the same bootstrap key `tenant_memberships` uses), PLUS a
//! `system_context` SELECT path so the auth middleware can read `enabled`
//! cross-context (it runs before tenant resolution). All writes flow through the
//! owner-scoped path.
//!
//! Recovery codes are stored as lowercase-hex SHA-256 hashes (reusing
//! `db::api_keys::hash_secret`); the plaintext is shown exactly once at verify
//! time and never persisted.
//!
//! Uses ONLY runtime sqlx (no compile-time macros — there is no DATABASE_URL at
//! build time).
use sqlx::PgPool;
use uuid::Uuid;

/// MFA enrollment state for a user, as surfaced to the owner / middleware.
#[derive(Debug, Clone)]
pub struct UserMfa {
    pub user_id: Uuid,
    pub secret: Vec<u8>,
    pub enabled: bool,
    pub verified_at: Option<chrono::DateTime<chrono::Utc>>,
    /// SHA-256 hashes of the unused recovery codes.
    pub recovery_codes: Vec<String>,
}

/// Set the owner GUC the RLS policy depends on, inside `tx`.
async fn set_user(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Fetch a user's MFA row (owner-scoped). `None` when not enrolled.
pub async fn get(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Option<UserMfa>> {
    let mut tx = pool.begin().await?;
    set_user(&mut tx, user_id).await?;
    let row: Option<(
        Uuid,
        Vec<u8>,
        bool,
        Option<chrono::DateTime<chrono::Utc>>,
        Vec<String>,
    )> = sqlx::query_as(
        "SELECT user_id, secret, enabled, verified_at, recovery_codes
           FROM user_mfa
          WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.map(
        |(user_id, secret, enabled, verified_at, recovery_codes)| UserMfa {
            user_id,
            secret,
            enabled,
            verified_at,
            recovery_codes,
        },
    ))
}

/// Whether `user_id` has a verified+enabled MFA enrollment. Runs WITHOUT an
/// owner GUC (the auth middleware calls this before tenant resolution), so it
/// elevates to `app.system='on'` for the read — guarded by the
/// `system_context_select` policy. FAIL-OPEN: any error (including the table
/// being absent before the migration runs) returns `Ok(false)` so a partial
/// deploy never locks everyone out.
pub async fn is_enabled(pool: &PgPool, user_id: Uuid) -> bool {
    async fn inner(pool: &PgPool, user_id: Uuid) -> sqlx::Result<bool> {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT set_config('app.system', 'on', true)")
            .execute(&mut *tx)
            .await?;
        let enabled: Option<bool> =
            sqlx::query_scalar("SELECT enabled FROM user_mfa WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(enabled.unwrap_or(false))
    }
    match inner(pool, user_id).await {
        Ok(v) => v,
        Err(err) => {
            tracing::debug!(error = %err, "mfa::is_enabled failed; failing open (not enrolled)");
            false
        }
    }
}

/// Start (or restart) enrollment: upsert the row with a fresh `secret`, set
/// `enabled = false`, and clear any prior recovery codes. Idempotent — re-enroll
/// before verifying simply rotates the pending secret. Owner-scoped.
pub async fn start_enrollment(
    pool: &PgPool,
    user_id: Uuid,
    secret: &[u8],
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    set_user(&mut tx, user_id).await?;
    sqlx::query(
        "INSERT INTO user_mfa (user_id, secret, enabled, verified_at, recovery_codes)
         VALUES ($1, $2, false, NULL, '{}')
         ON CONFLICT (user_id) DO UPDATE
             SET secret = EXCLUDED.secret,
                 enabled = false,
                 verified_at = NULL,
                 recovery_codes = '{}',
                 updated_at = now()",
    )
    .bind(user_id)
    .bind(secret)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Confirm enrollment: flip `enabled = true`, stamp `verified_at`, and store the
/// hashed recovery codes. Only acts on a still-pending (`enabled = false`) row
/// to avoid clobbering an already-active enrollment. Returns true if a row was
/// activated. Owner-scoped.
pub async fn confirm_enrollment(
    pool: &PgPool,
    user_id: Uuid,
    recovery_code_hashes: &[String],
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    set_user(&mut tx, user_id).await?;
    let res = sqlx::query(
        "UPDATE user_mfa
            SET enabled = true,
                verified_at = now(),
                recovery_codes = $2,
                updated_at = now()
          WHERE user_id = $1 AND enabled = false",
    )
    .bind(user_id)
    .bind(recovery_code_hashes)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Disable MFA: delete the enrollment row outright. Returns true if one existed.
/// Owner-scoped.
pub async fn disable(pool: &PgPool, user_id: Uuid) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    set_user(&mut tx, user_id).await?;
    let res = sqlx::query("DELETE FROM user_mfa WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Consume a one-time recovery code: if its hash is present in the row, remove it
/// and return true. Owner-scoped, atomic within the tx.
pub async fn consume_recovery_code(
    pool: &PgPool,
    user_id: Uuid,
    code_hash: &str,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    set_user(&mut tx, user_id).await?;
    let res = sqlx::query(
        "UPDATE user_mfa
            SET recovery_codes = array_remove(recovery_codes, $2),
                updated_at = now()
          WHERE user_id = $1
            AND enabled = true
            AND $2 = ANY(recovery_codes)",
    )
    .bind(user_id)
    .bind(code_hash)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}
