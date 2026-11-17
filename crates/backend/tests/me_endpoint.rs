//! Integration test for /v1/me with stubbed claims instead of Firebase.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware;
use axum::routing::get;
use axum::Router;
use http_body_util::BodyExt;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://aulalite:changeme@localhost:55432/aulalite".into());
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap()
}

#[derive(Clone)]
struct StubAuth {
    pool: sqlx::PgPool,
    firebase_uid: String,
    email: String,
}

async fn stub_middleware(
    axum::extract::State(state): axum::extract::State<StubAuth>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, backend::error::ApiError> {
    let claims = backend::auth::verify::FirebaseClaims {
        sub: state.firebase_uid.clone(),
        email: Some(state.email.clone()),
        email_verified: Some(true),
        name: None,
        picture: None,
        aud: "aulalite-dev".into(),
        iss: "https://securetoken.google.com/aulalite-dev".into(),
        exp: chrono::Utc::now().timestamp() + 600,
        iat: chrono::Utc::now().timestamp(),
        auth_time: None,
    };
    let user = backend::auth::jit_provision::ensure_user(&state.pool, &claims)
        .await
        .map_err(|err| backend::error::ApiError::Internal(err.to_string()))?;
    let is_platform_admin: bool =
        sqlx::query_scalar("SELECT is_platform_admin FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| backend::error::ApiError::Internal(err.to_string()))?;

    req.extensions_mut()
        .insert(backend::context::RequestContext {
            user_id: user.user_id,
            firebase_uid: user.firebase_uid,
            email: user.email,
            display_name: user.display_name,
            tenant_id: None,
            tenant_role: None,
            is_platform_admin,
            identity_scope: backend::auth::identity::IdentityScope::Global,
        });

    Ok(next.run(req).await)
}

// ---- POST /v1/me/claim-identity --------------------------------------------

/// Stands in for Firebase ID-token verification: returns fixed claims.
struct StubIdTokenVerifier {
    claims: Option<backend::auth::verify::FirebaseClaims>,
}

#[async_trait::async_trait]
impl backend::auth::verify::IdTokenVerifier for StubIdTokenVerifier {
    async fn verify_id_token(
        &self,
        _token: &str,
    ) -> Result<backend::auth::verify::FirebaseClaims, backend::auth::verify::VerifyError> {
        self.claims
            .clone()
            .ok_or_else(|| backend::auth::verify::VerifyError::Invalid("stub".into()))
    }
}

fn firebase_claims(
    uid: &str,
    email: &str,
    email_verified: Option<bool>,
) -> backend::auth::verify::FirebaseClaims {
    backend::auth::verify::FirebaseClaims {
        sub: uid.into(),
        email: Some(email.into()),
        email_verified,
        name: None,
        picture: None,
        aud: "aulalite-dev".into(),
        iss: "https://securetoken.google.com/aulalite-dev".into(),
        exp: chrono::Utc::now().timestamp() + 600,
        iat: chrono::Utc::now().timestamp(),
        auth_time: None,
    }
}

/// POST claim-identity as the caller `(firebase_uid, email)` (provisioned by
/// the stub middleware), with Firebase verification returning `claims`.
async fn post_claim(
    pool: &sqlx::PgPool,
    caller_uid: &str,
    caller_email: &str,
    claims: Option<backend::auth::verify::FirebaseClaims>,
) -> (StatusCode, serde_json::Value) {
    let stub = StubAuth {
        pool: pool.clone(),
        firebase_uid: caller_uid.into(),
        email: caller_email.into(),
    };
    let app = backend::handlers::me::claim_identity_router_for_tests(
        pool.clone(),
        std::sync::Arc::new(StubIdTokenVerifier { claims }),
    )
    .layer(middleware::from_fn_with_state(stub, stub_middleware));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/me/claim-identity")
                .header("authorization", "Bearer invite-session")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "firebase_id_token": "fresh-firebase-token" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

async fn user_by_email(pool: &sqlx::PgPool, email: &str) -> Vec<(Uuid, String)> {
    sqlx::query_as("SELECT id, firebase_uid FROM users WHERE lower(email::text) = lower($1)")
        .bind(email)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn claim_identity_relinks_synthetic_to_real_uid() {
    let pool = pool().await;
    let email = format!("claim_{}@example.test", Uuid::new_v4());
    let synthetic = backend::services::invite_session::invite_firebase_uid(&email);
    let real_uid = format!("fbreal_{}", Uuid::new_v4());

    // Provision the invite identity and give it a membership (what an invite
    // acceptance would have attached during the first session).
    let (_, _) = post_claim(&pool, &synthetic, &email, None).await;
    let rows = user_by_email(&pool, &email).await;
    assert_eq!(rows.len(), 1);
    let (user_id, uid) = rows[0].clone();
    assert_eq!(uid, synthetic);
    let tenant: Uuid = sqlx::query_scalar(
        "INSERT INTO tenants (slug, name, ownership_initialized_at)
         VALUES ($1, $1, NULL) RETURNING id",
    )
    .bind(format!("t-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tenant_memberships (tenant_id, user_id, role, status)
         VALUES ($1, $2, 'student', 'active')",
    )
    .bind(tenant)
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let (status, body) = post_claim(
        &pool,
        &synthetic,
        &email,
        Some(firebase_claims(
            &real_uid,
            &email.to_uppercase(),
            Some(true),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let rows = user_by_email(&pool, &email).await;
    assert_eq!(
        rows,
        vec![(user_id, real_uid.clone())],
        "same row, real uid"
    );
    let member_of: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(member_of, 1, "memberships stay with the relinked row");
}

#[tokio::test]
async fn claim_identity_rejects_email_mismatch() {
    let pool = pool().await;
    let email = format!("claim_{}@example.test", Uuid::new_v4());
    let synthetic = backend::services::invite_session::invite_firebase_uid(&email);
    let (status, body) = post_claim(
        &pool,
        &synthetic,
        &email,
        Some(firebase_claims(
            &format!("fbreal_{}", Uuid::new_v4()),
            "someone-else@example.test",
            Some(true),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(user_by_email(&pool, &email).await[0].1, synthetic);
}

#[tokio::test]
async fn claim_identity_rejects_unverified() {
    let pool = pool().await;
    let email = format!("claim_{}@example.test", Uuid::new_v4());
    let synthetic = backend::services::invite_session::invite_firebase_uid(&email);
    let real_uid = format!("fbreal_{}", Uuid::new_v4());
    for verified in [None, Some(false)] {
        let (status, body) = post_claim(
            &pool,
            &synthetic,
            &email,
            Some(firebase_claims(&real_uid, &email, verified)),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    }
    // An invalid Firebase token is rejected the same way.
    let (status, _) = post_claim(&pool, &synthetic, &email, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(user_by_email(&pool, &email).await[0].1, synthetic);
}

#[tokio::test]
async fn claim_identity_rejects_conflicting_existing_uid() {
    let pool = pool().await;
    let email = format!("claim_{}@example.test", Uuid::new_v4());
    let synthetic = backend::services::invite_session::invite_firebase_uid(&email);
    let real_uid = format!("fbreal_{}", Uuid::new_v4());
    sqlx::query("INSERT INTO users (firebase_uid, email) VALUES ($1, $2)")
        .bind(&real_uid)
        .bind(format!("other_{}@example.test", Uuid::new_v4()))
        .execute(&pool)
        .await
        .unwrap();

    let (status, body) = post_claim(
        &pool,
        &synthetic,
        &email,
        Some(firebase_claims(&real_uid, &email, Some(true))),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "identity_conflict", "{body}");
    assert_eq!(user_by_email(&pool, &email).await[0].1, synthetic);
}

#[tokio::test]
async fn claim_identity_rejects_a_non_invite_caller() {
    let pool = pool().await;
    let email = format!("claim_{}@example.test", Uuid::new_v4());
    let caller_uid = format!("fbuid_{}", Uuid::new_v4());
    let (status, body) = post_claim(
        &pool,
        &caller_uid,
        &email,
        Some(firebase_claims(
            &format!("fbreal_{}", Uuid::new_v4()),
            &email,
            Some(true),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(user_by_email(&pool, &email).await[0].1, caller_uid);
}

#[tokio::test]
async fn me_returns_user_after_jit_provision() {
    let pool = pool().await;
    let firebase_uid = format!("fbuid_{}", Uuid::new_v4());
    let email = format!("u_{}@example.test", Uuid::new_v4());

    let stub = StubAuth {
        pool: pool.clone(),
        firebase_uid: firebase_uid.clone(),
        email: email.clone(),
    };
    let app = Router::new()
        .route("/v1/me", get(backend::handlers::me::me))
        .layer(middleware::from_fn_with_state(stub, stub_middleware));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me")
                .header("authorization", "Bearer ignored-by-stub")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["firebase_uid"].as_str().unwrap(), firebase_uid);
    assert_eq!(
        json["email"].as_str().unwrap().to_lowercase(),
        email.to_lowercase()
    );
    assert_eq!(json["tenant_id"], serde_json::Value::Null);
}

#[tokio::test]
async fn user_preference_columns_default_update_and_reject_invalid() {
    let pool = pool().await;
    let firebase_uid = format!("fbuid_{}", Uuid::new_v4());
    let email = format!("u_{}@example.test", Uuid::new_v4());
    let claims = backend::auth::verify::FirebaseClaims {
        sub: firebase_uid,
        email: Some(email),
        email_verified: Some(true),
        name: None,
        picture: None,
        aud: "aulalite-dev".into(),
        iss: "https://securetoken.google.com/aulalite-dev".into(),
        exp: chrono::Utc::now().timestamp() + 600,
        iat: chrono::Utc::now().timestamp(),
        auth_time: None,
    };
    let user = backend::auth::jit_provision::ensure_user(&pool, &claims)
        .await
        .unwrap();

    // New users default to system/comfortable (migration 20260610000031).
    let (theme, density): (String, String) =
        sqlx::query_as("SELECT theme_preference, density_preference FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (theme.as_str(), density.as_str()),
        ("system", "comfortable")
    );

    // The PATCH handler's COALESCE update path persists valid values.
    let (theme, density): (String, String) = sqlx::query_as(
        "UPDATE users SET theme_preference = COALESCE($2, theme_preference), \
         density_preference = COALESCE($3, density_preference) \
         WHERE id = $1 RETURNING theme_preference, density_preference",
    )
    .bind(user.user_id)
    .bind(Some("dark"))
    .bind(None::<&str>)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((theme.as_str(), density.as_str()), ("dark", "comfortable"));

    // CHECK constraints reject unknown values defense-in-depth (the handler
    // validates first; the schema backstops direct writes).
    let err = sqlx::query("UPDATE users SET theme_preference = 'midnight' WHERE id = $1")
        .bind(user.user_id)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("users_theme_preference_check"),
        "expected check-constraint violation, got: {err}"
    );
}
