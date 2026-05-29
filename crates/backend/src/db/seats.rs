// crates/backend/src/db/seats.rs
//! Tenant-wide seat accounting for member-invite + seat-cap enforcement.
//!
//! SEAT MODEL = TENANT-WIDE: an institution (tenant) holds one subscription;
//! every member (teacher/student/ta/parent/org_admin) is a `tenant_memberships`
//! row (a seat). `plan.included_seats` is the total active-member cap and
//! `subscriptions.overage_behavior` decides what happens past it:
//!   * 'block'   — reject the seat-consuming action;
//!   * 'metered' — allow it (overage is billed elsewhere).
//!
//! The seat check compares `active_seats + pending_invites` against
//! `included_seats`: a pending invite is a reserved seat, so two admins can't
//! each invite "the last seat" concurrently.
//!
//! Runs inside ONE tenant-scoped tx so the `tenant_isolation` policies on
//! `tenant_memberships`, `tenant_invitations`, and `subscriptions` apply under
//! the non-bypass `aulalite_app` role. `plans` is global (no RLS).

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// A point-in-time seat picture for a tenant.
#[derive(Debug, Clone, Serialize)]
pub struct SeatUsage {
    /// Count of `active` tenant_memberships (occupied seats).
    pub active_seats: i64,
    /// Count of `pending` tenant_invitations (reserved seats).
    pub pending_invites: i64,
    /// The tenant's plan seat cap, or `None` if it has no subscription / plan.
    pub included_seats: Option<i64>,
    /// 'block' | 'metered'. Defaults to 'block' when there is no subscription.
    pub overage_behavior: String,
}

impl SeatUsage {
    /// True when `overage_behavior == 'block'` AND a cap exists AND
    /// `active_seats + pending_invites >= cap`. This is the single source of
    /// truth for "issuing another seat would exceed the plan".
    pub fn would_block(&self) -> bool {
        if self.overage_behavior != "block" {
            return false;
        }
        match self.included_seats {
            Some(cap) => self.active_seats + self.pending_invites >= cap,
            None => false,
        }
    }
}

/// Compute the tenant's current seat usage. Active seats and pending invites are
/// read under the tenant GUC; the cap + overage come from the tenant's
/// subscription joined to its plan (both `None`/default if there is no
/// subscription row).
pub async fn seat_usage(pool: &PgPool, tenant_id: Uuid) -> sqlx::Result<SeatUsage> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let active_seats: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tenant_memberships
          WHERE tenant_id = $1 AND status = 'active'",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    let pending_invites: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tenant_invitations
          WHERE tenant_id = $1 AND status = 'pending'",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    // The cap + overage come from the subscription -> plan. LEFT JOIN so a
    // missing plan still returns a row (cap NULL). If there is no subscription
    // at all, the query returns no row and we fall back to (None, 'block').
    let sub: Option<(Option<i64>, String)> = sqlx::query_as(
        "SELECT p.included_seats::bigint, s.overage_behavior
           FROM subscriptions s
           LEFT JOIN plans p ON p.id = s.plan_id
          WHERE s.tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;

    tx.commit().await?;

    let (included_seats, overage_behavior) = match sub {
        Some((cap, behavior)) => (cap, behavior),
        None => (None, "block".to_string()),
    };

    Ok(SeatUsage {
        active_seats,
        pending_invites,
        included_seats,
        overage_behavior,
    })
}

#[cfg(test)]
mod tests {
    use super::SeatUsage;

    fn usage(active: i64, pending: i64, cap: Option<i64>, behavior: &str) -> SeatUsage {
        SeatUsage {
            active_seats: active,
            pending_invites: pending,
            included_seats: cap,
            overage_behavior: behavior.to_string(),
        }
    }

    #[test]
    fn blocks_at_cap_when_block() {
        // 1 active + 0 pending, cap 1 -> at cap -> block.
        assert!(usage(1, 0, Some(1), "block").would_block());
        // active + pending counts toward the cap.
        assert!(usage(0, 1, Some(1), "block").would_block());
        // over cap also blocks.
        assert!(usage(2, 0, Some(1), "block").would_block());
    }

    #[test]
    fn allows_below_cap() {
        assert!(!usage(0, 0, Some(1), "block").would_block());
        assert!(!usage(1, 0, Some(2), "block").would_block());
    }

    #[test]
    fn metered_never_blocks() {
        assert!(!usage(5, 5, Some(1), "metered").would_block());
    }

    #[test]
    fn no_cap_never_blocks() {
        assert!(!usage(100, 100, None, "block").would_block());
    }
}
