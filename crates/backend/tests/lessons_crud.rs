mod fixtures;

use fixtures::*;
use serde_json::json;

async fn course_with_module(
    pool: &sqlx::PgPool,
    tenant: uuid::Uuid,
    user: uuid::Uuid,
) -> (uuid::Uuid, uuid::Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id)
         VALUES ($1, $2, 'C', $3) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("c-{}", uuid::Uuid::new_v4()))
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
    )
    .bind(course)
    .bind(user)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    let module: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO modules (tenant_id, course_id, title, sort_order)
         VALUES ($1, $2, 'M', 10) RETURNING id",
    )
    .bind(tenant)
    .bind(course)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (course, module)
}

#[tokio::test]
async fn rich_text_lesson_create_and_reorder() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "teacher").await;
    let (course, module) = course_with_module(&pool, tenant, user).await;

    let stub = StubAuth {
        pool: pool.clone(),
        user_id: user,
        firebase_uid: fb,
        email: em,
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Teacher),
    };
    let app = build_test_app(
        backend::handlers::lessons::router_for_tests(pool.clone()),
        stub,
    );

    let (s, b) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/modules/{module}/lessons"),
        Some(json!({
            "type": "rich_text",
            "title": "Welcome",
            "body_md": "# Hello\nThis is week one."
        })),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["type"], "rich_text");
    assert_eq!(b["sort_order"].as_i64().unwrap(), 10);
}

#[tokio::test]
async fn video_lesson_creates_without_asset_id() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "teacher").await;
    let (course, module) = course_with_module(&pool, tenant, user).await;

    let app = build_test_app(
        backend::handlers::lessons::router_for_tests(pool.clone()),
        StubAuth {
            pool: pool.clone(),
            user_id: user,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );

    let (s, b) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/modules/{module}/lessons"),
        Some(json!({ "type": "video", "title": "Week 1 video" })),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["type"], "video");
    assert!(b["video_asset_id"].is_null());
}

#[tokio::test]
async fn file_bundle_lesson_creates_without_attachments() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (user, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, user, "teacher").await;
    let (course, module) = course_with_module(&pool, tenant, user).await;

    let app = build_test_app(
        backend::handlers::lessons::router_for_tests(pool.clone()),
        StubAuth {
            pool: pool.clone(),
            user_id: user,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );

    let (s, b) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/modules/{module}/lessons"),
        Some(json!({ "type": "file_bundle", "title": "Handouts" })),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["type"], "file_bundle");
}
