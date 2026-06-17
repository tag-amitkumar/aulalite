mod fixtures;

use std::sync::Once;

use axum::http::StatusCode;
use backend::services::totp;
use fixtures::{
    attach_membership, build_test_app, create_tenant, create_user, fire, pool, StubAuth,
};
use serde_json::json;

const TEST_SESSION_SECRET: &str = "test-session-secret-with-enough-length";
static SSO_SESSION_SECRET: Once = Once::new();

fn ensure_session_secret() {
    SSO_SESSION_SECRET.call_once(|| {
        std::env::set_var("SSO_SESSION_SECRET", TEST_SESSION_SECRET);
    });
}

fn app(
    pool: sqlx::PgPool,
    user_id: uuid::Uuid,
    firebase_uid: &str,
    email: &str,
    tenant_id: uuid::Uuid,
) -> axum::Router {
    ensure_session_secret();
    build_test_app(
        backend::handlers::mfa::router_for_tests(pool.clone()),
        StubAuth {
            pool,
            user_id,
            firebase_uid: firebase_uid.to_string(),
            email: email.to_string(),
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

fn assert_stepup_token(body: &serde_json::Value, firebase_uid: &str, email: &str) {
    let token = body["stepup_token"].as_str().expect("stepup token");
    let claims = backend::services::oidc::verify_session_token(TEST_SESSION_SECRET, token)
        .expect("valid step-up token");
    assert_eq!(claims.sub, firebase_uid);
    assert_eq!(claims.email.as_deref(), Some(email));
    assert_eq!(claims.email_verified, Some(true));
    assert_eq!(claims.iss, backend::services::oidc::SSO_SESSION_ISS);
    assert_eq!(claims.aud, backend::services::oidc::SSO_SESSION_AUD);
}

#[tokio::test]
async fn totp_challenge_can_create_trusted_device() {
    let (pool, tenant, user, fb, email, secret) = enrolled_user().await;
    let app = app(pool.clone(), user, &fb, &email, tenant);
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
    assert_stepup_token(&body, &fb, &email);
    let token = body["trusted_device_token"].as_str().unwrap();
    assert!(token.len() >= 43);
    assert!(body["trusted_device_expires_at"].as_str().is_some());

    let rows = trusted_device_rows_for_token(&pool, user, token).await;
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn recovery_code_challenge_consumes_code_once() {
    let (pool, tenant, user, fb, email, _secret) = enrolled_user().await;
    let app = app(pool, user, &fb, &email, tenant);

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "code": "abcde-23456" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["used_recovery_code"], true);
    assert_stepup_token(&body, &fb, &email);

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
    let app = app(pool.clone(), user, &fb, &email, tenant);
    let code = totp::code_at(&secret, chrono::Utc::now().timestamp());
    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "code": code, "remember_device": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_stepup_token(&body, &fb, &email);
    let token = body["trusted_device_token"].as_str().unwrap().to_string();

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/auth/mfa/challenge",
        Some(json!({ "trusted_device_token": token })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_stepup_token(&body, &fb, &email);

    let (status, body) = fire(&app, "GET", "/v1/me/mfa/trusted-devices", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let devices = body["devices"].as_array().expect("devices");
    assert_eq!(devices.len(), 1, "{body}");
    assert_eq!(devices[0]["label"], "This device");
    assert!(devices[0]["last_used_at"].as_str().is_some(), "{body}");
    let id = devices[0]["id"].as_str().unwrap().to_string();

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

#[tokio::test]
async fn org_admin_can_reset_recovery_codes_without_disabling_mfa() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, admin_fb, admin_email) = create_user(&pool).await;
    let (target, _target_fb, _target_email) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;
    attach_membership(&pool, tenant, target, "student").await;

    let secret = totp::generate_secret();
    backend::db::mfa::start_enrollment(&pool, target, &secret)
        .await
        .unwrap();
    assert!(backend::db::mfa::confirm_enrollment(
        &pool,
        target,
        &[backend::db::api_keys::hash_secret("old-code")]
    )
    .await
    .unwrap());

    let app = build_test_app(
        backend::handlers::admin::mfa_admin_router_for_tests(pool.clone()),
        StubAuth {
            pool: pool.clone(),
            user_id: admin,
            firebase_uid: admin_fb,
            email: admin_email,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::OrgAdmin),
        },
    );

    let (status, body) = fire(
        &app,
        "POST",
        &format!("/v1/admin/tenant/memberships/{target}/mfa/recovery-codes"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["recovery_codes"].as_array().unwrap().len(), 10);
    assert!(backend::db::mfa::is_enabled(&pool, target).await);
}

#[tokio::test]
async fn student_cannot_reset_another_users_recovery_codes() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (student, student_fb, student_email) = create_user(&pool).await;
    let (target, _target_fb, _target_email) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    attach_membership(&pool, tenant, target, "student").await;

    let app = build_test_app(
        backend::handlers::admin::mfa_admin_router_for_tests(pool.clone()),
        StubAuth {
            pool,
            user_id: student,
            firebase_uid: student_fb,
            email: student_email,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );

    let (status, _body) = fire(
        &app,
        "POST",
        &format!("/v1/admin/tenant/memberships/{target}/mfa/recovery-codes"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
