mod fixtures;

use fixtures::*;
use serde_json::json;

#[tokio::test]
async fn invite_then_accept_email_link() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb_t, em_t) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;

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
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1,$2,$3,'teacher')",
    )
    .bind(course)
    .bind(teacher)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mock =
        std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new());
    let teacher_app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests(
            pool.clone(),
            mock.clone(),
            "http://localhost:3000".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: teacher,
            firebase_uid: fb_t,
            email: em_t,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );

    let invite_email = format!("newbie-{}@example.test", uuid::Uuid::new_v4());

    let (status, body) = fire(
        &teacher_app,
        "POST",
        &format!("/v1/courses/{course}/invitations"),
        Some(json!({ "email": invite_email, "role": "student" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, invite_email);
    assert!(calls[0]
        .1
        .starts_with("http://localhost:3000/accept-invite/"));

    let token: String = calls[0].1.rsplit('/').next().unwrap().to_string();

    let (newbie, fb_n, _) = create_user(&pool).await;
    sqlx::query("UPDATE users SET email = $1 WHERE id = $2")
        .bind(&invite_email)
        .bind(newbie)
        .execute(&pool)
        .await
        .unwrap();

    let newbie_app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests(
            pool.clone(),
            std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new()),
            "http://localhost:3000".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: newbie,
            firebase_uid: fb_n,
            email: invite_email.clone(),
            tenant_id: None,
            tenant_role: None,
        },
    );
    let (status, body) = fire(
        &newbie_app,
        "POST",
        &format!("/v1/invitations/{token}/accept"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["course_id"].as_str().unwrap(), course.to_string());
}

#[tokio::test]
async fn accept_rejects_when_email_mismatch() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;

    let real_email = format!("real-{}@example.test", uuid::Uuid::new_v4());
    let other_email = format!("other-{}@example.test", uuid::Uuid::new_v4());

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id)
         VALUES ($1,$2,'C2',$3) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("c2-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let token = format!("tok-{}", uuid::Uuid::new_v4());
    sqlx::query(
        "INSERT INTO course_invitations
            (tenant_id, course_id, email, role, token, expires_at, created_by)
         VALUES ($1,$2,$3,'student',$4, now()+interval '14 days', $5)",
    )
    .bind(tenant)
    .bind(course)
    .bind(&real_email)
    .bind(&token)
    .bind(teacher)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (other_user, fb, _) = create_user(&pool).await;
    sqlx::query("UPDATE users SET email = $1 WHERE id = $2")
        .bind(&other_email)
        .bind(other_user)
        .execute(&pool)
        .await
        .unwrap();

    let mock =
        std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new());
    let app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests(
            pool.clone(),
            mock,
            "http://localhost:3000".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: other_user,
            firebase_uid: fb,
            email: other_email,
            tenant_id: None,
            tenant_role: None,
        },
    );
    let (status, _) = fire(
        &app,
        "POST",
        &format!("/v1/invitations/{token}/accept"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 400);
}
