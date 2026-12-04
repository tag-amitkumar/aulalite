//! Public API (`/api/v1/*`, tenant-scoped API keys): course reads.
//!
//! Every query that decodes into `db::courses::CourseRow` must select all of
//! its columns. The public API keeps its own column lists, so a column added
//! to `CourseRow` (subject, class time) must be added there too, or every
//! endpoint that reads a course fails with a 500.

mod fixtures;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fixtures::*;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// GET with an API-key bearer token; returns (status, json body).
async fn get_with_key(app: &axum::Router, uri: &str, key: &str) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// API keys only authenticate for tenants whose billing allows access
/// (`tenant_access_allowed`), so give the tenant an active subscription.
async fn activate_tenant(pool: &PgPool, tenant: Uuid) {
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, plan_id, status, overage_behavior)
         VALUES ($1, 'starter', 'active', 'block')
         ON CONFLICT (tenant_id) DO UPDATE SET status = 'active'",
    )
    .bind(tenant)
    .execute(pool)
    .await
    .expect("activate subscription");
    sqlx::query("UPDATE tenants SET status = 'active' WHERE id = $1")
        .bind(tenant)
        .execute(pool)
        .await
        .expect("activate tenant");
}

/// Mint a `read` key for `tenant`; returns the bearer plaintext
/// (`ak_<prefix-hex>_<secret-hex>`, split on the last `_`).
async fn mint_read_key(pool: &PgPool, tenant: Uuid, creator: Uuid) -> String {
    let prefix = format!("ak_{}", &Uuid::new_v4().simple().to_string()[..12]);
    let secret = Uuid::new_v4().simple().to_string();
    backend::db::api_keys::insert(
        pool,
        tenant,
        "integration test",
        &prefix,
        &backend::db::api_keys::hash_secret(&secret),
        &["read".to_string()],
        creator,
    )
    .await
    .expect("insert api key");
    format!("{prefix}_{secret}")
}

/// A course with a subject and a class time, so every optional course
/// column holds a value.
async fn course_with_subject_and_class_time(pool: &PgPool, tenant: Uuid, owner: Uuid) -> Uuid {
    let subject: Uuid =
        sqlx::query_scalar("INSERT INTO subjects (tenant_id, name) VALUES ($1, $2) RETURNING id")
            .bind(tenant)
            .bind(format!("Physics {}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .expect("insert subject");
    sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, subject_id,
                              class_start_time, class_end_time)
         VALUES ($1, $2, 'Mechanics', $3, $4, '09:00', '10:00')
         RETURNING id",
    )
    .bind(tenant)
    .bind(format!("mechanics-{}", Uuid::new_v4()))
    .bind(owner)
    .bind(subject)
    .fetch_one(pool)
    .await
    .expect("insert course")
}

#[tokio::test]
async fn course_list_and_detail_read_courses_with_subject_and_class_time() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    activate_tenant(&pool, tenant).await;
    let (owner, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, owner, "org_owner").await;
    let course = course_with_subject_and_class_time(&pool, tenant, owner).await;
    let key = mint_read_key(&pool, tenant, owner).await;
    let app = backend::handlers::public_api::router_for_tests(pool.clone());

    let (status, body) = get_with_key(&app, "/api/v1/courses", &key).await;
    assert_eq!(status, StatusCode::OK, "list: {body}");
    let listed = body.as_array().expect("list is a JSON array");
    assert!(
        listed.iter().any(|c| c["id"] == json!(course.to_string())),
        "the tenant's course is listed: {body}"
    );

    let (status, body) = get_with_key(&app, &format!("/api/v1/courses/{course}"), &key).await;
    assert_eq!(status, StatusCode::OK, "detail: {body}");
    assert_eq!(body["id"], json!(course.to_string()));
    assert_eq!(body["title"], json!("Mechanics"));
}

#[tokio::test]
async fn course_detail_from_another_tenant_is_not_found() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    activate_tenant(&pool, tenant).await;
    let other = create_tenant(&pool).await;
    let (owner, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, owner, "org_owner").await;
    attach_membership(&pool, other, owner, "org_owner").await;
    let foreign_course = course_with_subject_and_class_time(&pool, other, owner).await;
    let key = mint_read_key(&pool, tenant, owner).await;
    let app = backend::handlers::public_api::router_for_tests(pool.clone());

    let (status, body) =
        get_with_key(&app, &format!("/api/v1/courses/{foreign_course}"), &key).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}
