mod fixtures;

use fixtures::*;
use serde_json::json;

#[tokio::test]
async fn teacher_can_create_course_then_read_back() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fbuid, email) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "teacher").await;

    let stub = StubAuth {
        pool: pool.clone(),
        user_id: user,
        firebase_uid: fbuid,
        email: email.clone(),
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Teacher),
    };

    let app = build_test_app(
        backend::handlers::courses::router_for_tests(pool.clone()),
        stub,
    );

    // POST /v1/courses
    let (status, body) = fire(
        &app,
        "POST",
        "/v1/courses",
        Some(json!({ "title": "Intro to Calculus" })),
    )
    .await;
    assert_eq!(status, 200, "create returned {body}");
    assert_eq!(body["slug"], "intro-to-calculus");
    let id = body["id"].as_str().unwrap().to_string();

    // GET /v1/courses/:id
    let (status, body) = fire(&app, "GET", &format!("/v1/courses/{id}"), None).await;
    assert_eq!(status, 200);
    assert_eq!(body["title"], "Intro to Calculus");
    assert_eq!(body["status"], "draft");

    // GET /v1/courses (list)
    let (status, body) = fire(&app, "GET", "/v1/courses", None).await;
    assert_eq!(status, 200);
    let arr = body.as_array().unwrap();
    // Must contain the created course (other tests may have created courses too)
    assert!(arr.iter().any(|c| c["id"].as_str() == Some(&id)));
}

#[tokio::test]
async fn slug_dedups_when_title_collides() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fbuid, email) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "teacher").await;

    let stub = StubAuth {
        pool: pool.clone(),
        user_id: user,
        firebase_uid: fbuid,
        email,
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Teacher),
    };
    let app = build_test_app(
        backend::handlers::courses::router_for_tests(pool.clone()),
        stub,
    );

    let (s1, _) = fire(&app, "POST", "/v1/courses",
        Some(json!({ "title": "Algebra" }))).await;
    let (s2, b2) = fire(&app, "POST", "/v1/courses",
        Some(json!({ "title": "Algebra" }))).await;
    assert_eq!(s1, 200);
    assert_eq!(s2, 200);
    assert_eq!(b2["slug"], "algebra-2");
}

#[tokio::test]
async fn student_cannot_create_course() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fbuid, email) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "student").await;

    let stub = StubAuth {
        pool: pool.clone(),
        user_id: user,
        firebase_uid: fbuid,
        email,
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Student),
    };
    let app = build_test_app(
        backend::handlers::courses::router_for_tests(pool.clone()),
        stub,
    );

    let (status, _) = fire(&app, "POST", "/v1/courses",
        Some(json!({ "title": "x" }))).await;
    assert_eq!(status, 403);
}
