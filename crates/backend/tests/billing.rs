// crates/backend/tests/billing.rs
//
// Integration tests for the billing HTTP API. These exercise:
//   * webhook idempotency (same event id twice -> second is a no-op),
//   * a `customer.subscription.updated` event writing the subscription row,
//   * `GET /v1/admin/billing` returning plan + subscription + usage,
//   * `GET /v1/admin/billing` being 403 for a student,
//   * a bad webhook signature -> 400 (valid header crafted with a known secret,
//     then tampered).
//
// They are COMPILE-ONLY in CI without a live Postgres: every test opens a real
// pool via `fixtures::pool()`, so they only execute when `DATABASE_URL` points
// at a migrated database. The harness mirrors the other integration tests.

mod fixtures;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fixtures::*;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use tower::ServiceExt;

type HmacSha256 = Hmac<Sha256>;

const TEST_WEBHOOK_SECRET: &str = "whsec_test_secret_billing";

/// Compute the hex `v1` signature Stripe would send for `payload` at time `t`,
/// matching `services::billing::verify_webhook_signature`'s scheme
/// (`HMAC-SHA256("{t}.{payload}")`).
fn stripe_sign(secret: &str, t: i64, payload: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(payload);
    let bytes = mac.finalize().into_bytes();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Build a billing test state with the mock Stripe client and the known
/// webhook secret.
fn billing_state(pool: &sqlx::PgPool) -> backend::handlers::billing::BillingTestState {
    backend::handlers::billing::BillingTestState {
        pool: pool.clone(),
        stripe: Arc::new(backend::services::billing::MockStripeClient::new()),
        stripe_webhook_secret: Some(TEST_WEBHOOK_SECRET.to_string()),
        app_origin: "https://app.test".to_string(),
    }
}

/// Fire a POST at the (no-auth) webhook router with a raw body + signature
/// header. Returns just the status (the webhook returns no JSON body).
async fn fire_webhook(
    app: &axum::Router,
    raw_body: &str,
    sig_header: Option<&str>,
) -> StatusCode {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/stripe/webhook")
        .header("content-type", "application/json");
    if let Some(sig) = sig_header {
        builder = builder.header("stripe-signature", sig);
    }
    let req = builder.body(Body::from(raw_body.to_string())).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    resp.status()
}

/// Read the raw count of stripe_events rows for an id (for the idempotency
/// assertion).
async fn stripe_event_count(pool: &sqlx::PgPool, event_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM stripe_events WHERE id = $1")
        .bind(event_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Read a tenant's subscription row (status, plan_id) directly, bypassing the
/// API. The webhook writes under the tenant GUC, so we set it here too.
async fn read_subscription(
    pool: &sqlx::PgPool,
    tenant: uuid::Uuid,
) -> Option<(String, String)> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT status, plan_id FROM subscriptions WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    row
}

/// Set a tenant's stripe_customer_id so webhook events can resolve it by
/// customer. Runs with the tenant GUC set for RLS.
async fn set_tenant_customer(pool: &sqlx::PgPool, tenant: uuid::Uuid, customer_id: &str) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE tenants SET stripe_customer_id = $2 WHERE id = $1")
        .bind(tenant)
        .bind(customer_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// Build a `customer.subscription.updated` event JSON for the given tenant,
/// plan, and status, resolving the tenant via metadata.tenant_id.
fn subscription_updated_event(
    event_id: &str,
    tenant: uuid::Uuid,
    plan_id: &str,
    status: &str,
) -> Value {
    let now = chrono::Utc::now().timestamp();
    json!({
        "id": event_id,
        "type": "customer.subscription.updated",
        "data": {
            "object": {
                "id": "sub_test_123",
                "status": status,
                "customer": "cus_test_123",
                "current_period_start": now,
                "current_period_end": now + 2_592_000,
                "trial_end": Value::Null,
                "metadata": { "tenant_id": tenant.to_string(), "plan_id": plan_id },
                "items": {
                    "data": [ { "price": { "id": plan_id, "lookup_key": plan_id } } ]
                }
            }
        }
    })
}

#[tokio::test]
async fn webhook_is_idempotent_on_repeated_event_id() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    set_tenant_customer(&pool, tenant, "cus_test_123").await;

    let app = build_test_app_no_auth(backend::handlers::billing::webhook_router_for_tests(
        billing_state(&pool),
    ));

    let event_id = format!("evt_idem_{}", uuid::Uuid::new_v4());
    let event = subscription_updated_event(&event_id, tenant, "pro", "active");
    // Serialize once; sign EXACTLY those bytes so verification matches.
    let raw = serde_json::to_string(&event).unwrap();
    let t = chrono::Utc::now().timestamp();
    let sig = stripe_sign(TEST_WEBHOOK_SECRET, t, raw.as_bytes());
    let header = format!("t={t},v1={sig}");

    // First delivery: processed.
    let s1 = fire_webhook(&app, &raw, Some(&header)).await;
    assert_eq!(s1, 200);
    assert_eq!(stripe_event_count(&pool, &event_id).await, 1);

    // Second delivery (same id): no-op, still 200, still exactly one ledger row.
    let s2 = fire_webhook(&app, &raw, Some(&header)).await;
    assert_eq!(s2, 200);
    assert_eq!(
        stripe_event_count(&pool, &event_id).await,
        1,
        "duplicate event must not insert a second ledger row"
    );
}

#[tokio::test]
async fn subscription_updated_event_writes_subscription_row() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    set_tenant_customer(&pool, tenant, "cus_test_123").await;

    let app = build_test_app_no_auth(backend::handlers::billing::webhook_router_for_tests(
        billing_state(&pool),
    ));

    let event_id = format!("evt_upd_{}", uuid::Uuid::new_v4());
    let event = subscription_updated_event(&event_id, tenant, "pro", "active");
    let raw = serde_json::to_string(&event).unwrap();
    let t = chrono::Utc::now().timestamp();
    let sig = stripe_sign(TEST_WEBHOOK_SECRET, t, raw.as_bytes());
    let header = format!("t={t},v1={sig}");

    let status = fire_webhook(&app, &raw, Some(&header)).await;
    assert_eq!(status, 200);

    let row = read_subscription(&pool, tenant).await;
    assert_eq!(row, Some(("active".to_string(), "pro".to_string())));
}

#[tokio::test]
async fn webhook_rejects_bad_signature_with_400() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    set_tenant_customer(&pool, tenant, "cus_test_123").await;

    let app = build_test_app_no_auth(backend::handlers::billing::webhook_router_for_tests(
        billing_state(&pool),
    ));

    let event_id = format!("evt_badsig_{}", uuid::Uuid::new_v4());
    let event = subscription_updated_event(&event_id, tenant, "pro", "active");
    let raw = serde_json::to_string(&event).unwrap();
    let t = chrono::Utc::now().timestamp();

    // Valid header over the real body, then tamper the body so the HMAC no
    // longer matches -> verification fails -> 400.
    let sig = stripe_sign(TEST_WEBHOOK_SECRET, t, raw.as_bytes());
    let header = format!("t={t},v1={sig}");
    let tampered = raw.replace("active", "past_due");
    assert_ne!(tampered, raw, "tamper must change the body");

    let status = fire_webhook(&app, &tampered, Some(&header)).await;
    assert_eq!(status, 400, "tampered body must fail signature check");

    // The event must NOT have been recorded (we reject before dedupe).
    assert_eq!(stripe_event_count(&pool, &event_id).await, 0);

    // Sanity: the correctly-signed original is accepted.
    let ok = fire_webhook(&app, &raw, Some(&header)).await;
    assert_eq!(ok, 200);
}

#[tokio::test]
async fn get_admin_billing_returns_plan_subscription_and_usage() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    // Seed a subscription row on the 'pro' plan via the db layer (tenant GUC).
    backend::db::billing::upsert_subscription(
        &pool,
        tenant,
        "pro",
        "active",
        Some(chrono::Utc::now()),
        Some(chrono::Utc::now() + chrono::Duration::days(30)),
        None,
        Some("sub_seed_1"),
    )
    .await
    .unwrap();

    let app = build_test_app(
        backend::handlers::billing::router_for_tests(billing_state(&pool)),
        StubAuth {
            pool: pool.clone(),
            user_id: admin,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::OrgAdmin),
        },
    );

    let (s, body) = fire(&app, "GET", "/v1/admin/billing", None).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["plan"]["id"], "pro");
    assert_eq!(body["subscription"]["plan_id"], "pro");
    assert_eq!(body["subscription"]["status"], "active");
    assert_eq!(body["overage_behavior"], "block");
    // Usage block is always present; the admin themselves is one active seat.
    assert!(body["usage"]["active_seats"].as_i64().unwrap() >= 1);
    assert_eq!(body["usage"]["included_seats"], 250);
    assert!(body["usage"]["class_minutes_used"].as_i64().is_some());
    assert!(body["usage"]["recording_gb_used"].as_f64().is_some());
}

#[tokio::test]
async fn get_admin_billing_is_403_for_student() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;

    let app = build_test_app(
        backend::handlers::billing::router_for_tests(billing_state(&pool)),
        StubAuth {
            pool: pool.clone(),
            user_id: student,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );

    let (s, _) = fire(&app, "GET", "/v1/admin/billing", None).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn checkout_session_returns_url_for_admin() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    let app = build_test_app(
        backend::handlers::billing::router_for_tests(billing_state(&pool)),
        StubAuth {
            pool: pool.clone(),
            user_id: admin,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::OrgAdmin),
        },
    );

    let (s, body) = fire(
        &app,
        "POST",
        "/v1/admin/billing/checkout-session",
        Some(json!({ "plan_id": "pro" })),
    )
    .await;
    assert_eq!(s, 200, "{body}");
    // MockStripeClient returns a deterministic mock url.
    assert!(body["url"]
        .as_str()
        .unwrap()
        .starts_with("https://mock.stripe/checkout/"));
}

#[tokio::test]
async fn patch_overage_updates_behavior_for_admin() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    // Need an existing subscription row for the overage UPDATE to affect a row.
    backend::db::billing::upsert_subscription(
        &pool, tenant, "starter", "active", None, None, None, None,
    )
    .await
    .unwrap();

    let app = build_test_app(
        backend::handlers::billing::router_for_tests(billing_state(&pool)),
        StubAuth {
            pool: pool.clone(),
            user_id: admin,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::OrgAdmin),
        },
    );

    let (s, _) = fire(
        &app,
        "PATCH",
        "/v1/admin/billing/overage",
        Some(json!({ "overage_behavior": "metered" })),
    )
    .await;
    assert_eq!(s, 200);

    // Verify the row changed.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let behavior: String =
        sqlx::query_scalar("SELECT overage_behavior FROM subscriptions WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(behavior, "metered");
}
