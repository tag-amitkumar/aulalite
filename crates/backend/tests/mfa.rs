mod fixtures;

use std::sync::Once;

use axum::http::StatusCode;
use backend::services::totp;
use fixtures::{
    attach_membership, build_test_app, create_tenant, create_user, fire, pool, StubAuth,
};
use serde_json::json;

static SSO_SESSION_SECRET: Once = Once::new();

fn ensure_session_secret() {
    SSO_SESSION_SECRET.call_once(|| {
        std::env::set_var(
            "SSO_SESSION_SECRET",
            "test-session-secret-with-enough-length",
        );
    });
}

fn app(
    pool: sqlx::PgPool,
    user_id: uuid::Uuid,
    firebase_uid: String,
    email: String,
    tenant_id: uuid::Uuid,
) -> axum::Router {
    ensure_session_secret();
    build_test_app(
        backend::handlers::mfa::router_for_tests(pool.clone()),
        StubAuth {
            pool,
            user_id,
            firebase_uid,
            email,
            tenant_id: Some(tenant_id),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    )
}

async fn enrolled_user() -> (
    sqlx::PgPool,
    uuid::Uuid,
    uuid::Uuid,
    String,
    String,
    Vec<u8>,
) {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fb, email) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "student").await;
    let secret = totp::generate_secret();
    let hashes = vec![backend::db::api_keys::hash_secret("abcde-23456")];
    backend::db::mfa::start_enrollment(&pool, user, &secret)
        .await
        .unwrap();
    assert!(backend::db::mfa::confirm_enrollment(&pool, user, &hashes)
        .await
        .unwrap());
    (pool, tenant, user, fb, email, secret)
}

async fn trusted_device_rows_for_token(
    pool: &sqlx::PgPool,
    user_id: uuid::Uuid,
    token: &str,
) -> i64 {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();

    let rows = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_mfa_trusted_devices
          WHERE user_id = $1 AND token_hash = $2",
    )
    .bind(user_id)
    .bind(backend::db::mfa::trusted_device_hash(token))
    .fetch_one(&mut *tx)
    .await
    .unwrap();

    tx.commit().await.unwrap();
    rows
}

#[tokio::test]
async fn totp_challenge_can_create_trusted_device() {
    let (pool, tenant, user, fb, email, secret) = enrolled_user().await;
    let app = app(pool.clone(), user, fb, email, tenant);
    let code = totp::code_at(&secret, chrono::Utc::now().timestamp());

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({
            "code": code,
            "remember_device": true,
            "device_label": "Work laptop"
        })),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["stepped_up"], true);
    assert_eq!(body["used_recovery_code"], false);
    assert!(body["stepup_token"].as_str().unwrap().len() > 20);
    let token = body["trusted_device_token"].as_str().unwrap();
    assert!(token.len() >= 43);
    assert!(body["trusted_device_expires_at"].as_str().is_some());

    let rows = trusted_device_rows_for_token(&pool, user, token).await;
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn recovery_code_challenge_consumes_code_once() {
    let (pool, tenant, user, fb, email, _secret) = enrolled_user().await;
    let app = app(pool, user, fb, email, tenant);

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "code": "abcde-23456" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["used_recovery_code"], true);

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "code": "abcde-23456" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_code");
}

#[tokio::test]
async fn trusted_device_challenge_succeeds_then_revoke_blocks_it() {
    let (pool, tenant, user, fb, email, secret) = enrolled_user().await;
    let app = app(pool.clone(), user, fb, email, tenant);
    let code = totp::code_at(&secret, chrono::Utc::now().timestamp());
    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "code": code, "remember_device": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["trusted_device_token"].as_str().unwrap().to_string();

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "trusted_device_token": token })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = fire(&app, "GET", "/v1/me/mfa/trusted-devices", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["devices"][0]["id"].as_str().unwrap().to_string();

    let (status, body) = fire(
        &app,
        "DELETE",
        &format!("/v1/me/mfa/trusted-devices/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "trusted_device_token": token })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "trusted_device_revoked");
}
