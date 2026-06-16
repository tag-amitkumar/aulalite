// crates/backend/src/db/member_invitations.rs
//! Tenant member-invite data layer: invitations that (re)create
//! `tenant_memberships` (seats) under a role.
//!
//! Two paths with different RLS handling, mirroring `db::parent`:
//!   * Staff-facing reads/writes (`create_invitation`, `list_invitations`,
//!     `revoke_invitation`) run inside a tx with the tenant GUC set, so the
//!     strict `tenant_isolation` policy on `tenant_invitations` applies under
//!     the non-bypass `aulalite_app` role.
//!   * Acceptance (`accept_pending_for_email`) runs INSIDE the JIT-provisioning
//!     tx, where no per-request tenant context exists and several tenants may be
//!     touched at once. It delegates to the `accept_tenant_invitations_for_email`
//!     SECURITY DEFINER function (migration `20260529000025_tenant_invitations.sql`).
//!
//! SEAT NOTE: seat-cap enforcement is done at CREATION time by the handlers via
//! `db::seats::seat_usage`; neither this module nor the acceptance fn does seat
//! math, matching the parent-invitation pattern.
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// A pending/accepted/revoked tenant member invitation row.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InvitationRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub email: String,
    pub role: String,
    pub status: String,
    pub created_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub accepted_at: Option<chrono::DateTime<chrono::Utc>>,
}

const INVITATION_SELECT: &str = "SELECT id, tenant_id, email::text AS email, role, status, \
     created_by, created_at, accepted_at FROM tenant_invitations";

const INVITATION_RETURNING: &str = "id, tenant_id, email::text AS email, role, status, \
     created_by, created_at, accepted_at";

/// Create (or return the existing) pending invitation for `(tenant_id, email)`.
/// Idempotent against the pending partial-unique index: a second call with the
/// same `(tenant, email)` while a pending row exists returns that row rather
/// than erroring (mirrors parent + course invitations). Runs with the tenant
/// GUC set so RLS applies.
pub async fn create_invitation(
    pool: &PgPool,
    tenant_id: Uuid,
    email: &str,
    role: &str,
    created_by: Uuid,
) -> sqlx::Result<InvitationRow> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    // Try to insert. The pending partial-unique can collide; DO NOTHING then
    // re-select so a repeated invite is a no-op that still returns the row.
    let inserted: Option<InvitationRow> =
        sqlx::query_as::<_, InvitationRow>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO tenant_invitations (tenant_id, email, role, created_by)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING
         RETURNING {INVITATION_RETURNING}"
        )))
        .bind(tenant_id)
        .bind(email)
        .bind(role)
        .bind(created_by)
        .fetch_optional(&mut *tx)
        .await?;

    let row = match inserted {
        Some(row) => row,
        None => {
            // Collided with the existing pending row — re-select it.
            sqlx::query_as::<_, InvitationRow>(sqlx::AssertSqlSafe(format!(
                "{INVITATION_SELECT}
                  WHERE tenant_id = $1
                    AND lower(email::text) = lower($2)
                    AND status = 'pending'"
            )))
            .bind(tenant_id)
            .bind(email)
            .fetch_one(&mut *tx)
            .await?
        }
    };

    tx.commit().await?;
    Ok(row)
}

/// List a tenant's member invitations, newest first. Runs with the tenant GUC
/// set so RLS applies.
pub async fn list_invitations(pool: &PgPool, tenant_id: Uuid) -> sqlx::Result<Vec<InvitationRow>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let rows = sqlx::query_as::<_, InvitationRow>(sqlx::AssertSqlSafe(format!(
        "{INVITATION_SELECT} WHERE tenant_id = $1 ORDER BY created_at DESC"
    )))
    .bind(tenant_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(rows)
}

/// Revoke a pending invitation (set status='revoked'). Returns true if a pending
/// row was flipped, false if it did not exist / was already non-pending. Scoped
/// to the tenant via both the WHERE clause and RLS.
pub async fn revoke_invitation(pool: &PgPool, tenant_id: Uuid, id: Uuid) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let res = sqlx::query(
        "UPDATE tenant_invitations
            SET status = 'revoked'
          WHERE id = $1 AND tenant_id = $2 AND status = 'pending'",
    )
    .bind(id)
    .bind(tenant_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Accept every pending tenant invitation matching `email`, ACROSS ALL TENANTS,
/// for the just-provisioned `user_id`. Runs inside the caller's JIT-provisioning
/// tx (no per-request tenant GUC). Delegates to the SECURITY DEFINER SQL
/// function so the cross-tenant writes bypass the strict per-table RLS policy.
/// Returns the number of invitations accepted.
pub async fn accept_pending_for_email(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    email: &str,
) -> sqlx::Result<usize> {
    let count: i32 = sqlx::query_scalar("SELECT accept_tenant_invitations_for_email($1, $2)")
        .bind(user_id)
        .bind(email)
        .fetch_one(&mut **tx)
        .await?;
    Ok(clamp_accept_count(count))
}

/// Clamp the SECURITY DEFINER fn's signed count to a non-negative `usize`.
/// Defensive against an unexpected negative (the fn never returns one, but the
/// SQL type is INTEGER): a negative would otherwise wrap to a huge `usize`.
fn clamp_accept_count(count: i32) -> usize {
    count.max(0) as usize
}

#[cfg(test)]
mod tests {
    use super::clamp_accept_count;

    #[test]
    fn clamp_accept_count_passes_through_non_negative() {
        assert_eq!(clamp_accept_count(0), 0);
        assert_eq!(clamp_accept_count(2), 2);
        assert_eq!(clamp_accept_count(i32::MAX), i32::MAX as usize);
    }

    #[test]
    fn clamp_accept_count_floors_negative_at_zero() {
        assert_eq!(clamp_accept_count(-1), 0);
        assert_eq!(clamp_accept_count(i32::MIN), 0);
    }
}
