// crates/backend/src/handlers/billing.rs
//
// Billing HTTP API: org-admin billing dashboard + checkout + overage controls,
// plus the PUBLIC Stripe webhook receiver.
//
// Routing split mirrors the rest of the codebase:
//   * `routes()`         — AUTHED admin endpoints, merged into the require_auth
//                          router in lib.rs (org-admin / platform-admin gated).
//   * `webhook_routes()` — the PUBLIC `POST /v1/stripe/webhook`, merged like the
//                          mediamtx callbacks router WITHOUT the require_auth
//                          layer (Stripe carries no Firebase token).
//
// Each handler body lives in an `_inner` fn taking the bits it needs (pool +
// stripe client + secret + origin) so the production handlers and the
// `router_for_tests` mirrors share one implementation.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::billing::StripeClient;
use crate::AppState;

// ============================================================================
// DTOs (the frontend mirrors these exact serde field names + types)
// ============================================================================

/// A billing plan as surfaced to the admin UI. Mirrors `db::billing::PlanRow`
/// minus the internal `stripe_price_id`.
#[derive(Debug, Clone, Serialize)]
pub struct PlanDto {
    pub id: String,
    pub name: String,
    pub monthly_price_cents: i32,
    pub included_seats: i32,
    pub included_class_minutes: i32,
    pub included_recording_gb: i32,
}

impl From<db::billing::PlanRow> for PlanDto {
    fn from(p: db::billing::PlanRow) -> Self {
        PlanDto {
            id: p.id,
            name: p.name,
            monthly_price_cents: p.monthly_price_cents,
            included_seats: p.included_seats,
            included_class_minutes: p.included_class_minutes,
            included_recording_gb: p.included_recording_gb,
        }
    }
}

/// The tenant's subscription row as surfaced to the admin UI.
#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionDto {
    pub plan_id: String,
    pub status: String,
    pub current_period_start: Option<chrono::DateTime<chrono::Utc>>,
    pub current_period_end: Option<chrono::DateTime<chrono::Utc>>,
    pub trial_ends_at: Option<chrono::DateTime<chrono::Utc>>,
    pub stripe_subscription_id: Option<String>,
    pub overage_behavior: String,
}

impl From<db::billing::SubscriptionRow> for SubscriptionDto {
    fn from(s: db::billing::SubscriptionRow) -> Self {
        SubscriptionDto {
            plan_id: s.plan_id,
            status: s.status,
            current_period_start: s.current_period_start,
            current_period_end: s.current_period_end,
            trial_ends_at: s.trial_ends_at,
            stripe_subscription_id: s.stripe_subscription_id,
            overage_behavior: s.overage_behavior,
        }
    }
}

/// Usage-on-read for the current billing period (calendar month), paired with
/// the plan's included caps so the UI can render used/included + soft-cap state.
/// `*_included` are `None` when the tenant has no plan/subscription resolved.
#[derive(Debug, Clone, Serialize)]
pub struct UsageDto {
    pub active_seats: i64,
    pub included_seats: Option<i32>,
    pub class_minutes_used: i64,
    pub included_class_minutes: Option<i32>,
    /// Recording bytes converted to GB (bytes / 1e9), rounded to 3 decimals.
    pub recording_gb_used: f64,
    pub included_recording_gb: Option<i32>,
}

/// Top-level billing dashboard payload for `GET /v1/admin/billing`.
#[derive(Debug, Clone, Serialize)]
pub struct BillingDto {
    pub plan: Option<PlanDto>,
    pub subscription: Option<SubscriptionDto>,
    pub usage: UsageDto,
    pub overage_behavior: String,
    /// The full plan catalogue, so the admin UI can offer upgrades without a
    /// second endpoint (cheapest first, matching `list_plans`).
    pub plans: Vec<PlanDto>,
}

// ============================================================================
// Routers
// ============================================================================

/// Authed admin billing endpoints. Merged into the require_auth router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/admin/billing", routing::get(get_billing))
        .route(
            "/v1/admin/billing/checkout-session",
            routing::post(checkout_session),
        )
        .route(
            "/v1/admin/billing/overage",
            routing::patch(patch_overage),
        )
}

/// PUBLIC Stripe webhook router. Merged WITHOUT the require_auth layer (the
/// request carries a Stripe signature header, never a Firebase token).
pub fn webhook_routes() -> Router<AppState> {
    Router::new().route("/v1/stripe/webhook", routing::post(stripe_webhook))
}

// ----------------------------------------------------------------------------
// Test routers (mirror the live_sessions `router_for_tests` pattern).
// ----------------------------------------------------------------------------

/// State carrying just what the billing handlers need, for integration tests
/// that exercise the endpoints without constructing a full `AppState`.
#[derive(Clone)]
pub struct BillingTestState {
    pub pool: PgPool,
    pub stripe: Arc<dyn StripeClient>,
    pub stripe_webhook_secret: Option<String>,
    pub app_origin: String,
}

#[doc(hidden)]
pub fn router_for_tests(state: BillingTestState) -> Router {
    Router::new()
        .route("/v1/admin/billing", routing::get(get_billing_t))
        .route(
            "/v1/admin/billing/checkout-session",
            routing::post(checkout_session_t),
        )
        .route("/v1/admin/billing/overage", routing::patch(patch_overage_t))
        .with_state(state)
}

#[doc(hidden)]
pub fn webhook_router_for_tests(state: BillingTestState) -> Router {
    Router::new()
        .route("/v1/stripe/webhook", routing::post(stripe_webhook_t))
        .with_state(state)
}

// ============================================================================
// GET /v1/admin/billing
// ============================================================================

fn is_admin(ctx: &RequestContext) -> bool {
    ctx.is_platform_admin || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin))
}

async fn get_billing_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<BillingDto>, ApiError> {
    if !is_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let subscription = db::billing::get_subscription(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // The plan is whichever the subscription points at; `None` if the tenant
    // has no subscription row yet (never started checkout / pre-provisioned).
    let plan = match subscription.as_ref() {
        Some(sub) => db::billing::get_plan(pool, &sub.plan_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        None => None,
    };

    let usage_totals = db::billing::compute_usage(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let usage = UsageDto {
        active_seats: usage_totals.active_seats,
        included_seats: plan.as_ref().map(|p| p.included_seats),
        class_minutes_used: usage_totals.class_minutes_used,
        included_class_minutes: plan.as_ref().map(|p| p.included_class_minutes),
        // bytes / 1e9, rounded to milli-GB so the UI shows a stable figure.
        recording_gb_used: (usage_totals.recording_bytes_used as f64 / 1e9 * 1000.0).round()
            / 1000.0,
        included_recording_gb: plan.as_ref().map(|p| p.included_recording_gb),
    };

    // `overage_behavior` defaults to the schema default when no subscription
    // exists yet, so the UI always has a value to render.
    let overage_behavior = subscription
        .as_ref()
        .map(|s| s.overage_behavior.clone())
        .unwrap_or_else(|| "block".to_string());

    let plans = db::billing::list_plans(pool)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .into_iter()
        .map(PlanDto::from)
        .collect();

    Ok(Json(BillingDto {
        plan: plan.map(PlanDto::from),
        subscription: subscription.map(SubscriptionDto::from),
        usage,
        overage_behavior,
        plans,
    }))
}

async fn get_billing(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<BillingDto>, ApiError> {
    get_billing_inner(&s.pool, &ctx).await
}

async fn get_billing_t(
    State(s): State<BillingTestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<BillingDto>, ApiError> {
    get_billing_inner(&s.pool, &ctx).await
}

// ============================================================================
// POST /v1/admin/billing/checkout-session
// ============================================================================

#[derive(Deserialize)]
pub struct CheckoutRequest {
    pub plan_id: String,
}

#[derive(Serialize)]
pub struct CheckoutResponse {
    pub url: String,
}

/// Resolve the success/cancel urls: prefer explicit `STRIPE_SUCCESS_URL` /
/// `STRIPE_CANCEL_URL` env, otherwise fall back to `<app_origin>/admin/billing`.
fn checkout_urls(app_origin: &str) -> (String, String) {
    let default = format!("{}/admin/billing", app_origin.trim_end_matches('/'));
    let success = std::env::var("STRIPE_SUCCESS_URL").unwrap_or_else(|_| default.clone());
    let cancel = std::env::var("STRIPE_CANCEL_URL").unwrap_or_else(|_| default);
    (success, cancel)
}

async fn checkout_session_inner(
    pool: &PgPool,
    stripe: &dyn StripeClient,
    app_origin: &str,
    ctx: &RequestContext,
    body: CheckoutRequest,
) -> Result<Json<CheckoutResponse>, ApiError> {
    if !is_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let plan = db::billing::get_plan(pool, &body.plan_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest(format!("unknown plan: {}", body.plan_id)))?;

    // Reuse an existing Stripe customer if we have one persisted; otherwise let
    // Stripe attach by `client_reference_id`/metadata (set inside the client).
    let existing_customer = db::billing::get_tenant_stripe_customer(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let (success_url, cancel_url) = checkout_urls(app_origin);

    let session = stripe
        .create_checkout_session(
            tenant_id,
            &plan,
            existing_customer.as_deref(),
            &success_url,
            &cancel_url,
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Audit-log the intent. Best-effort metadata records the target plan.
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "billing.checkout_started",
        "subscription",
        tenant_id,
        Some(serde_json::json!({ "plan_id": plan.id })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(CheckoutResponse { url: session.url }))
}

async fn checkout_session(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CheckoutRequest>,
) -> Result<Json<CheckoutResponse>, ApiError> {
    checkout_session_inner(&s.pool, s.stripe.as_ref(), &s.app_origin, &ctx, body).await
}

async fn checkout_session_t(
    State(s): State<BillingTestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CheckoutRequest>,
) -> Result<Json<CheckoutResponse>, ApiError> {
    checkout_session_inner(&s.pool, s.stripe.as_ref(), &s.app_origin, &ctx, body).await
}

// ============================================================================
// PATCH /v1/admin/billing/overage
// ============================================================================

#[derive(Deserialize)]
pub struct OverageRequest {
    pub overage_behavior: String,
}

async fn patch_overage_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    body: OverageRequest,
) -> Result<StatusCode, ApiError> {
    if !is_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    if !matches!(body.overage_behavior.as_str(), "block" | "metered") {
        return Err(ApiError::BadRequest(format!(
            "overage_behavior must be 'block' or 'metered', got '{}'",
            body.overage_behavior
        )));
    }

    let updated = db::billing::set_overage_behavior(pool, tenant_id, &body.overage_behavior)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !updated {
        // No subscription row to update — surface a clean 404 so the UI can
        // prompt the admin to start a subscription first.
        return Err(ApiError::NotFound);
    }

    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "billing.overage_changed",
        "subscription",
        tenant_id,
        Some(serde_json::json!({ "overage_behavior": body.overage_behavior })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(StatusCode::OK)
}

async fn patch_overage(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<OverageRequest>,
) -> Result<StatusCode, ApiError> {
    patch_overage_inner(&s.pool, &ctx, body).await
}

async fn patch_overage_t(
    State(s): State<BillingTestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<OverageRequest>,
) -> Result<StatusCode, ApiError> {
    patch_overage_inner(&s.pool, &ctx, body).await
}

// ============================================================================
// POST /v1/stripe/webhook  (PUBLIC)
// ============================================================================

/// Map a Stripe subscription status string to our `subscriptions.status` enum
/// (`'trialing' | 'active' | 'past_due' | 'canceled'`). Unknown Stripe states
/// (`incomplete`, `unpaid`, …) collapse to the closest safe value.
fn map_stripe_status(stripe_status: &str) -> &'static str {
    match stripe_status {
        "trialing" => "trialing",
        "active" => "active",
        "past_due" => "past_due",
        "canceled" | "incomplete_expired" => "canceled",
        // `unpaid` is effectively a dunning-failed state; treat as past_due so
        // the tenant keeps (degraded) access while we chase payment.
        "unpaid" => "past_due",
        // `incomplete`, `paused`, and any future-additive states map to
        // trialing as the least-privileged "not yet active" bucket.
        _ => "trialing",
    }
}

/// Convert a Stripe unix timestamp (seconds) into a chrono UTC datetime.
fn ts_to_dt(v: &serde_json::Value, key: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    v.get(key)
        .and_then(|x| x.as_i64())
        .and_then(|secs| chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0))
}

/// Pull the price's plan id (our `plans.id`) from a subscription object. Stripe
/// nests it at `items.data[0].price.id`; we also accept a `lookup_key` or our
/// own `metadata.plan_id` as overrides. Returns `None` when nothing resolves.
fn resolve_plan_id(sub_obj: &serde_json::Value) -> Option<String> {
    // Prefer an explicit plan id stamped in metadata (set when we create the
    // checkout session) — robust against price-id / plan-id divergence.
    if let Some(pid) = sub_obj
        .get("metadata")
        .and_then(|m| m.get("plan_id"))
        .and_then(|p| p.as_str())
    {
        if !pid.is_empty() {
            return Some(pid.to_string());
        }
    }
    let price = sub_obj
        .get("items")
        .and_then(|i| i.get("data"))
        .and_then(|d| d.as_array())
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("price"))?;
    // A `lookup_key` (e.g. "pro") maps cleanly to our plan id when configured.
    if let Some(lk) = price.get("lookup_key").and_then(|v| v.as_str()) {
        if !lk.is_empty() {
            return Some(lk.to_string());
        }
    }
    price.get("id").and_then(|v| v.as_str()).map(str::to_string)
}

/// Extract the Stripe customer id from an event object (`customer` is either a
/// string id or an expanded object with an `id`).
fn customer_id_of(obj: &serde_json::Value) -> Option<String> {
    match obj.get("customer") {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(serde_json::Value::Object(o)) => {
            o.get("id").and_then(|v| v.as_str()).map(str::to_string)
        }
        _ => None,
    }
}

/// Resolve the tenant a Stripe object belongs to. Preference order:
///   1. `metadata.tenant_id` on the object (set when we create checkout).
///   2. `tenants.stripe_customer_id` matching the object's `customer`.
async fn resolve_tenant(
    pool: &PgPool,
    obj: &serde_json::Value,
) -> Result<Option<Uuid>, ApiError> {
    if let Some(tid) = obj
        .get("metadata")
        .and_then(|m| m.get("tenant_id"))
        .and_then(|t| t.as_str())
    {
        if let Ok(uuid) = Uuid::parse_str(tid) {
            return Ok(Some(uuid));
        }
    }
    if let Some(cid) = customer_id_of(obj) {
        return db::billing::tenant_for_stripe_customer(pool, &cid)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()));
    }
    Ok(None)
}

/// Apply a subscription object to our `subscriptions` row, resolving tenant +
/// plan. `forced_status` overrides the object's own status (used by the
/// deleted/payment events). No-op (logs a warn) when tenant/plan can't resolve.
async fn apply_subscription(
    pool: &PgPool,
    sub_obj: &serde_json::Value,
    forced_status: Option<&str>,
) -> Result<(), ApiError> {
    let Some(tenant_id) = resolve_tenant(pool, sub_obj).await? else {
        tracing::warn!("stripe webhook: could not resolve tenant for subscription event; skipping");
        return Ok(());
    };
    let Some(plan_id) = resolve_plan_id(sub_obj) else {
        tracing::warn!(%tenant_id, "stripe webhook: could not resolve plan id; skipping");
        return Ok(());
    };
    // Guard against a price/lookup id that isn't one of our plans (FK would
    // otherwise 500). Skip with a warn so the webhook still 200s.
    if db::billing::get_plan(pool, &plan_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .is_none()
    {
        tracing::warn!(%tenant_id, %plan_id, "stripe webhook: plan id not in catalog; skipping");
        return Ok(());
    }

    let status = forced_status
        .map(str::to_string)
        .unwrap_or_else(|| {
            map_stripe_status(sub_obj.get("status").and_then(|v| v.as_str()).unwrap_or(""))
                .to_string()
        });
    let period_start = ts_to_dt(sub_obj, "current_period_start");
    let period_end = ts_to_dt(sub_obj, "current_period_end");
    let trial_end = ts_to_dt(sub_obj, "trial_end");
    let stripe_sub_id = sub_obj.get("id").and_then(|v| v.as_str());

    db::billing::upsert_subscription(
        pool,
        tenant_id,
        &plan_id,
        &status,
        period_start,
        period_end,
        trial_end,
        stripe_sub_id,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(())
}

/// Update only the status on an existing subscription row, resolving tenant by
/// the object's customer/metadata. Used by invoice.* events whose object is an
/// invoice (not a subscription), so we don't have plan/period info to upsert.
async fn force_status_for_customer(
    pool: &PgPool,
    obj: &serde_json::Value,
    status: &str,
) -> Result<(), ApiError> {
    let Some(tenant_id) = resolve_tenant(pool, obj).await? else {
        tracing::warn!("stripe webhook: could not resolve tenant for invoice event; skipping");
        return Ok(());
    };
    // Load the existing row to preserve plan/period; only the status changes.
    let Some(existing) = db::billing::get_subscription(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    else {
        tracing::warn!(%tenant_id, "stripe webhook: no subscription row to update status; skipping");
        return Ok(());
    };
    db::billing::upsert_subscription(
        pool,
        tenant_id,
        &existing.plan_id,
        status,
        existing.current_period_start,
        existing.current_period_end,
        existing.trial_ends_at,
        existing.stripe_subscription_id.as_deref(),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(())
}

async fn stripe_webhook_inner(
    pool: &PgPool,
    webhook_secret: Option<&str>,
    headers: &HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    // 1. Verify signature (or skip with a warn outside production).
    match webhook_secret {
        Some(secret) => {
            let sig = headers
                .get("stripe-signature")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| ApiError::BadRequest("missing Stripe-Signature header".into()))?;
            let now = chrono::Utc::now().timestamp();
            if let Err(e) =
                crate::services::billing::verify_webhook_signature(&body, sig, secret, 300, now)
            {
                tracing::warn!(?e, "stripe webhook signature verification failed");
                return Err(ApiError::BadRequest("invalid signature".into()));
            }
        }
        None => {
            tracing::warn!(
                "STRIPE_WEBHOOK_SECRET unset (non-prod): skipping webhook signature verification"
            );
        }
    }

    // 2. Parse the event envelope.
    let event: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid json: {e}")))?;
    let event_id = event
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::BadRequest("event missing id".into()))?;
    let event_type = event
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::BadRequest("event missing type".into()))?;
    let object = event
        .get("data")
        .and_then(|d| d.get("object"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    // 3. Idempotency: dedupe on the global ledger. If we've seen this id before,
    //    no-op with 200 immediately.
    let first_seen = db::billing::record_stripe_event(pool, event_id, event_type)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !first_seen {
        tracing::info!(%event_id, %event_type, "stripe webhook: duplicate event, no-op");
        return Ok(StatusCode::OK);
    }

    // 4. Dispatch on event type. Anything unrecognised is a 200 no-op.
    match event_type {
        "customer.subscription.created" | "customer.subscription.updated" => {
            apply_subscription(pool, &object, None).await?;
        }
        "customer.subscription.deleted" => {
            apply_subscription(pool, &object, Some("canceled")).await?;
        }
        "invoice.payment_failed" => {
            force_status_for_customer(pool, &object, "past_due").await?;
        }
        "invoice.payment_succeeded" => {
            force_status_for_customer(pool, &object, "active").await?;
        }
        "checkout.session.completed" => {
            // Best-effort: link the Stripe customer to our tenant so later
            // subscription events resolve by customer id.
            if let Some(tenant_id) = resolve_tenant(pool, &object).await? {
                if let Some(cid) = customer_id_of(&object) {
                    if let Err(e) =
                        db::billing::set_tenant_stripe_customer(pool, tenant_id, &cid).await
                    {
                        tracing::warn!(?e, %tenant_id, "stripe webhook: failed to link customer to tenant");
                    }
                }
            }
        }
        other => {
            tracing::info!(%event_id, event_type = %other, "stripe webhook: unhandled event type, no-op");
        }
    }

    Ok(StatusCode::OK)
}

async fn stripe_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    stripe_webhook_inner(&s.pool, s.stripe_webhook_secret.as_deref(), &headers, body).await
}

async fn stripe_webhook_t(
    State(s): State<BillingTestState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    stripe_webhook_inner(&s.pool, s.stripe_webhook_secret.as_deref(), &headers, body).await
}
