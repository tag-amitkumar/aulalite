use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, sqlx::FromRow)]
pub struct OwnershipTransferRow {
    pub previous_owner_user_id: Uuid,
    pub new_owner_user_id: Uuid,
    pub transferred_at: chrono::DateTime<chrono::Utc>,
}

/// Invoke the actor-validating, audited ownership transfer boundary. The
/// caller must have set `app.user_id` and `app.tenant_id` on this transaction;
/// the SQL function derives and verifies the owner from that context.
pub async fn transfer_ownership(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    target_user_id: Uuid,
) -> sqlx::Result<OwnershipTransferRow> {
    sqlx::query_as("SELECT * FROM transfer_tenant_ownership($1, $2)")
        .bind(tenant_id)
        .bind(target_user_id)
        .fetch_one(&mut **tx)
        .await
}

// ---------------------------------------------------------------------------
// Live-class end-of-session policy (migration 20260912000008)
// ---------------------------------------------------------------------------

/// Per-tenant policy that seeds `live_sessions.auto_end_at` at go-live and
/// drives the "ending soon" warning sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::FromRow, serde::Serialize)]
pub struct LiveEndPolicyRow {
    /// When false, sessions in this tenant go live with `auto_end_at = NULL`
    /// and the sweep never ends them.
    pub live_auto_end_enabled: bool,
    /// Minutes added to a session's scheduled duration to form its deadline.
    pub live_auto_end_grace_minutes: i32,
    /// How long before the deadline the room is warned. 0 disables the warning.
    pub live_end_warning_minutes: i32,
}

/// Bounds mirroring `tenants_live_auto_end_grace_minutes_check` and
/// `tenants_live_end_warning_minutes_check`. Validate against these in the
/// handler so an out-of-range setting is a 4xx rather than a 500 raised by the
/// CHECK constraint.
pub const MAX_AUTO_END_GRACE_MINUTES: i32 = 480;
pub const MAX_END_WARNING_MINUTES: i32 = 60;

/// Validates a proposed live-end policy against those CHECK constraints.
/// `None` means "leave this column alone", so an unset field always passes.
///
/// Note that the two ranges overlap: a warning window longer than the grace
/// window is legal at the database level (it just means the warning fires
/// before the class was even scheduled to finish), so it is deliberately not
/// rejected here either.
pub fn validate_live_end_policy(
    grace_minutes: Option<i32>,
    warning_minutes: Option<i32>,
) -> Result<(), &'static str> {
    if let Some(grace) = grace_minutes {
        if !(0..=MAX_AUTO_END_GRACE_MINUTES).contains(&grace) {
            return Err("live_auto_end_grace_minutes must be between 0 and 480");
        }
    }
    if let Some(warning) = warning_minutes {
        if !(0..=MAX_END_WARNING_MINUTES).contains(&warning) {
            return Err("live_end_warning_minutes must be between 0 and 60");
        }
    }
    Ok(())
}

/// Reads the tenant's live-end policy. Returns `None` when the tenant row is
/// not visible to this executor's RLS context.
pub async fn fetch_live_end_policy<'e, E>(
    executor: E,
    tenant_id: Uuid,
) -> sqlx::Result<Option<LiveEndPolicyRow>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, LiveEndPolicyRow>(
        "SELECT live_auto_end_enabled, live_auto_end_grace_minutes,
                live_end_warning_minutes
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(executor)
    .await
}

/// Patches the tenant's live-end policy. Every argument is `COALESCE`d, so
/// `None` leaves that column untouched — the same partial-patch shape the rest
/// of `tenants` uses. Returns `None` when the tenant row is not visible to this
/// transaction's RLS context.
///
/// Callers MUST run [`validate_live_end_policy`] first: the CHECK constraints
/// would otherwise surface as an opaque 500.
///
/// Changing the policy does not retroactively move the deadline of a session
/// that is already live — `auto_end_at` was stamped at go-live and stays
/// authoritative for that class.
pub async fn patch_live_end_policy(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    auto_end_enabled: Option<bool>,
    grace_minutes: Option<i32>,
    warning_minutes: Option<i32>,
) -> sqlx::Result<Option<LiveEndPolicyRow>> {
    sqlx::query_as::<_, LiveEndPolicyRow>(
        "UPDATE tenants
            SET live_auto_end_enabled = COALESCE($2, live_auto_end_enabled),
                live_auto_end_grace_minutes =
                    COALESCE($3, live_auto_end_grace_minutes),
                live_end_warning_minutes =
                    COALESCE($4, live_end_warning_minutes),
                updated_at = now()
          WHERE id = $1
        RETURNING live_auto_end_enabled, live_auto_end_grace_minutes,
                  live_end_warning_minutes",
    )
    .bind(tenant_id)
    .bind(auto_end_enabled)
    .bind(grace_minutes)
    .bind(warning_minutes)
    .fetch_optional(&mut **tx)
    .await
}

#[cfg(test)]
mod tests {
    use super::{validate_live_end_policy, MAX_AUTO_END_GRACE_MINUTES, MAX_END_WARNING_MINUTES};

    #[test]
    fn policy_bounds_match_the_check_constraints() {
        assert_eq!(MAX_AUTO_END_GRACE_MINUTES, 480);
        assert_eq!(MAX_END_WARNING_MINUTES, 60);
    }

    #[test]
    fn unset_fields_always_validate() {
        assert!(validate_live_end_policy(None, None).is_ok());
    }

    #[test]
    fn boundary_values_are_accepted() {
        // 0 grace = end exactly at the scheduled finish; 0 warning = no warning.
        assert!(validate_live_end_policy(Some(0), Some(0)).is_ok());
        assert!(validate_live_end_policy(Some(480), Some(60)).is_ok());
        assert!(validate_live_end_policy(Some(30), Some(5)).is_ok());
    }

    #[test]
    fn out_of_range_values_are_rejected_before_the_database_sees_them() {
        assert!(validate_live_end_policy(Some(-1), None).is_err());
        assert!(validate_live_end_policy(Some(481), None).is_err());
        assert!(validate_live_end_policy(None, Some(-1)).is_err());
        assert!(validate_live_end_policy(None, Some(61)).is_err());
    }
}
