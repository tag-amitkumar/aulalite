// crates/backend/src/db/billing.rs
//! Billing data layer: the global `plans` catalog, the per-tenant
//! `subscriptions` row, and the global `stripe_events` idempotency ledger.
//!
//! RLS handling mirrors the rest of the codebase:
//!   * `plans` is GLOBAL (no tenant_id, no RLS) — read with no GUC.
//!   * `subscriptions` is TENANT-SCOPED with a strict `tenant_isolation` policy
//!     (see `migrations/20260529000024_billing.sql`); reads/writes therefore run
//!     inside a tx with `app.tenant_id` set, so the policy applies under the
//!     non-bypass `aulalite_app` role.
//!   * `stripe_events` is GLOBAL (no RLS) — the webhook arrives server-to-server
//!     with no tenant context, so dedupe writes run on the pool directly.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// A row from the global `plans` catalog.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PlanRow {
    pub id: String,
    pub name: String,
    pub monthly_price_cents: i32,
    pub included_seats: i32,
    pub included_class_minutes: i32,
    pub included_recording_gb: i32,
    pub stripe_price_id: Option<String>,
}

/// A tenant's billing subscription row (PK = tenant_id).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SubscriptionRow {
    pub tenant_id: Uuid,
    pub plan_id: String,
    pub status: String,
    pub current_period_start: Option<chrono::DateTime<chrono::Utc>>,
    pub current_period_end: Option<chrono::DateTime<chrono::Utc>>,
    pub trial_ends_at: Option<chrono::DateTime<chrono::Utc>>,
    pub stripe_subscription_id: Option<String>,
    pub overage_behavior: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const PLAN_SELECT: &str = "SELECT id, name, monthly_price_cents, included_seats, \
     included_class_minutes, included_recording_gb, stripe_price_id FROM plans";

const SUBSCRIPTION_COLS: &str = "tenant_id, plan_id, status, current_period_start, \
     current_period_end, trial_ends_at, stripe_subscription_id, overage_behavior, \
     created_at, updated_at";

/// List the global plan catalog, ordered by monthly price ascending. `plans`
/// has no RLS, so this reads directly off the pool with no tenant GUC.
pub async fn list_plans(pool: &PgPool) -> sqlx::Result<Vec<PlanRow>> {
    sqlx::query_as::<_, PlanRow>(sqlx::AssertSqlSafe(format!(
        "{PLAN_SELECT} ORDER BY monthly_price_cents ASC"
    )))
    .fetch_all(pool)
    .await
}

/// Fetch a single plan by id, or `None` if no such plan exists.
pub async fn get_plan(pool: &PgPool, id: &str) -> sqlx::Result<Option<PlanRow>> {
    sqlx::query_as::<_, PlanRow>(sqlx::AssertSqlSafe(format!("{PLAN_SELECT} WHERE id = $1")))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Fetch the subscription row for `tenant_id`, or `None` if the tenant has no
/// subscription yet. Runs inside a tx with the tenant GUC set so the
/// `tenant_isolation` RLS policy applies.
pub async fn get_subscription(
    pool: &PgPool,
    tenant_id: Uuid,
) -> sqlx::Result<Option<SubscriptionRow>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<_, SubscriptionRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBSCRIPTION_COLS} FROM subscriptions WHERE tenant_id = $1"
    )))
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Insert-or-update the subscription row for `tenant_id` from a Stripe webhook.
/// `overage_behavior`, `created_at`, and `updated_at` are NOT touched here on
/// conflict beyond bumping `updated_at` — overage is set via
/// [`set_overage_behavior`]. Runs with the tenant GUC set so RLS applies.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_subscription(
    pool: &PgPool,
    tenant_id: Uuid,
    plan_id: &str,
    status: &str,
    period_start: Option<chrono::DateTime<chrono::Utc>>,
    period_end: Option<chrono::DateTime<chrono::Utc>>,
    trial_ends_at: Option<chrono::DateTime<chrono::Utc>>,
    stripe_sub_id: Option<&str>,
) -> sqlx::Result<SubscriptionRow> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<_, SubscriptionRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO subscriptions
            (tenant_id, plan_id, status, current_period_start, current_period_end,
             trial_ends_at, stripe_subscription_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id) DO UPDATE SET
            plan_id = EXCLUDED.plan_id,
            status = EXCLUDED.status,
            current_period_start = EXCLUDED.current_period_start,
            current_period_end = EXCLUDED.current_period_end,
            trial_ends_at = EXCLUDED.trial_ends_at,
            stripe_subscription_id = EXCLUDED.stripe_subscription_id,
            updated_at = now()
         RETURNING {SUBSCRIPTION_COLS}"
    )))
    .bind(tenant_id)
    .bind(plan_id)
    .bind(status)
    .bind(period_start)
    .bind(period_end)
    .bind(trial_ends_at)
    .bind(stripe_sub_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Set a tenant's overage behavior (`'block'` | `'metered'`). Returns true if a
/// subscription row existed and was updated. Runs with the tenant GUC set.
pub async fn set_overage_behavior(
    pool: &PgPool,
    tenant_id: Uuid,
    behavior: &str,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let res = sqlx::query(
        "UPDATE subscriptions SET overage_behavior = $2, updated_at = now()
          WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .bind(behavior)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Usage computed on-read for the current billing period (calendar month).
///
/// All three figures are derived from existing tables — there is no
/// `usage_counters` table (see the migration header). Computed inside a single
/// tenant-scoped tx so the RLS policies on `tenant_memberships`, `live_sessions`
/// and `recordings` apply under the non-bypass `aulalite_app` role.
#[derive(Debug, Clone, Serialize)]
pub struct UsageTotals {
    /// Count of `active` tenant_memberships (the seat figure).
    pub active_seats: i64,
    /// Total live-class wall-clock minutes this period, summed over the
    /// tenant's ended live_sessions (`actual_ended_at - actual_started_at`).
    pub class_minutes_used: i64,
    /// Total recording bytes stored this period (sum of linked file_assets'
    /// `size_bytes`); the handler divides by 1e9 to present GB.
    pub recording_bytes_used: i64,
}

/// Compute the tenant's usage for the current calendar month. Seats are a
/// point-in-time count (not period-bounded); class minutes and recording bytes
/// are bounded to rows created/occurring within `date_trunc('month', now())`.
///
/// `class_minutes_used` sums each session's actual wall-clock duration
/// (`actual_ended_at - actual_started_at`), which is the natural per-class
/// minute figure; attendee-seconds (`attendance.total_seconds`) are NOT summed
/// here because that would multiply by viewer count. Sessions still live (no
/// `actual_ended_at`) contribute nothing until they end.
pub async fn compute_usage(pool: &PgPool, tenant_id: Uuid) -> sqlx::Result<UsageTotals> {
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

    // Wall-clock minutes of ended sessions whose actual start falls in the
    // current month. COALESCE to 0 when there are no rows.
    let class_minutes_used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(
                    FLOOR(SUM(EXTRACT(EPOCH FROM (actual_ended_at - actual_started_at))) / 60.0),
                    0)::bigint
           FROM live_sessions
          WHERE tenant_id = $1
            AND actual_started_at IS NOT NULL
            AND actual_ended_at IS NOT NULL
            AND actual_started_at >= date_trunc('month', now())",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    // Bytes of recording-linked file_assets created this month. We join via the
    // `recordings` table (recording -> file_asset) so we only count produced
    // class recordings, not arbitrary uploads.
    let recording_bytes_used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(fa.size_bytes), 0)::bigint
           FROM recordings r
           JOIN file_assets fa ON fa.id = r.file_asset_id
          WHERE r.tenant_id = $1
            AND fa.status = 'available'
            AND r.created_at >= date_trunc('month', now())",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(UsageTotals {
        active_seats,
        class_minutes_used,
        recording_bytes_used,
    })
}

/// Resolve a tenant by its `stripe_customer_id`, or `None` if no tenant carries
/// that customer id. Used by the webhook (server-to-server, no tenant GUC) to
/// map a Stripe customer back to our tenant. `tenants` is readable here because
/// the webhook runs on the pool directly; the policy `tenants_self_access` only
/// applies when a tenant GUC is set, and with none set the lookup returns the
/// row regardless (the backend role is the trusted webhook path).
pub async fn tenant_for_stripe_customer(
    pool: &PgPool,
    customer_id: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM tenants WHERE stripe_customer_id = $1")
        .bind(customer_id)
        .fetch_optional(pool)
        .await
}

/// Persist `customer_id` onto `tenants.stripe_customer_id` for `tenant_id`.
/// Used by the checkout flow (to remember the customer we created/passed) and
/// by `checkout.session.completed` (best-effort customer→tenant link). Runs
/// with the tenant GUC set so the `tenants_self_access` policy applies.
pub async fn set_tenant_stripe_customer(
    pool: &PgPool,
    tenant_id: Uuid,
    customer_id: &str,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE tenants SET stripe_customer_id = $2, updated_at = now() WHERE id = $1")
        .bind(tenant_id)
        .bind(customer_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Read the existing `stripe_customer_id` for a tenant (set during a prior
/// checkout). Runs with the tenant GUC set so RLS applies.
pub async fn get_tenant_stripe_customer(
    pool: &PgPool,
    tenant_id: Uuid,
) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT stripe_customer_id FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(row.flatten())
}

/// Record a Stripe event id in the global idempotency ledger. Returns `true`
/// if this is the FIRST time we've seen the event (insert happened), `false`
/// if it was already present (duplicate delivery — caller should no-op).
///
/// `stripe_events` has no RLS (Stripe ids are global, no tenant context on the
/// webhook), so this writes directly on the pool.
pub async fn record_stripe_event(
    pool: &PgPool,
    event_id: &str,
    event_type: &str,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "INSERT INTO stripe_events (id, event_type) VALUES ($1, $2)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(event_id)
    .bind(event_type)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}
