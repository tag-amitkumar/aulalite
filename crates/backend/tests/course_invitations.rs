mod fixtures;

use fixtures::*;
use serde_json::json;

async fn seed_blocking_seat_cap(pool: &sqlx::PgPool, tenant: uuid::Uuid, seats: i32) {
    let plan_id = format!("plan-{}", uuid::Uuid::new_v4());
    sqlx::query(
        "INSERT INTO plans (id, name, monthly_price_cents, included_seats,
                            included_class_minutes, included_recording_gb)
         VALUES ($1, 'Seat test', 0, $2, 0, 0)",
    )
    .bind(&plan_id)
    .bind(seats)
    .execute(pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, plan_id, status, overage_behavior)
         VALUES ($1, $2, 'active', 'block')",
    )
    .bind(tenant)
    .bind(plan_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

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
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'C', $3, 'published') RETURNING id",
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
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'C2', $3, 'published') RETURNING id",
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
    .bind(backend::services::invite_token::hash_invite_token(&token))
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

#[tokio::test]
async fn acceptance_respects_seat_cap_and_keeps_invitation_pending() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb_t, em_t) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    seed_blocking_seat_cap(&pool, tenant, 1).await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'Seat capped course', $3, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("seat-course-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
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
    let invite_email = format!("seat-newbie-{}@example.test", uuid::Uuid::new_v4());
    let (status, body) = fire(
        &teacher_app,
        "POST",
        &format!("/v1/courses/{course}/invitations"),
        Some(json!({ "email": invite_email, "role": "student" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let invitation_id = body["invitation_id"].as_str().unwrap();
    let token = mock.calls()[0].1.rsplit('/').next().unwrap().to_string();

    let (student, fb_s, _) = create_user(&pool).await;
    sqlx::query("UPDATE users SET email = $1 WHERE id = $2")
        .bind(&invite_email)
        .bind(student)
        .execute(&pool)
        .await
        .unwrap();
    let student_app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests(
            pool.clone(),
            std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new()),
            "http://localhost:3000".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: student,
            firebase_uid: fb_s,
            email: invite_email,
            tenant_id: None,
            tenant_role: None,
        },
    );

    let (status, body) = fire(
        &student_app,
        "POST",
        &format!("/v1/invitations/{token}/accept"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "conflict: seat_limit_reached");

    let invitation_status: String =
        sqlx::query_scalar("SELECT status FROM course_invitations WHERE id = $1")
            .bind(invitation_id.parse::<uuid::Uuid>().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(invitation_status, "pending");
    let course_membership_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM course_memberships WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course)
    .bind(student)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(course_membership_count, 0);
}

#[tokio::test]
async fn revoke_invitation_rejects_an_id_from_a_sibling_course() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, firebase_uid, email) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let authorized_course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'Authorized', $3, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("authorized-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let sibling_course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'Sibling', $3, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("sibling-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    for course in [authorized_course, sibling_course] {
        sqlx::query(
            "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
             VALUES ($1, $2, $3, 'teacher')",
        )
        .bind(course)
        .bind(teacher)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests(
            pool.clone(),
            std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new()),
            "http://localhost:3000".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: teacher,
            firebase_uid,
            email,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );
    let invite_email = format!("nested-{}@example.test", uuid::Uuid::new_v4());
    let (status, created) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{sibling_course}/invitations"),
        Some(json!({ "email": invite_email, "role": "student" })),
    )
    .await;
    assert_eq!(status, 200, "{created}");
    let invitation_id = created["invitation_id"].as_str().unwrap();
    let (status, _) = fire(
        &app,
        "DELETE",
        &format!("/v1/courses/{authorized_course}/invitations/{invitation_id}"),
        None,
    )
    .await;
    assert_eq!(status, 404);

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM course_invitations WHERE id = $1")
        .bind(invitation_id.parse::<uuid::Uuid>().unwrap())
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(status, "pending");
}

/// Creates a tenant, a teacher and a published course the teacher teaches,
/// and returns a teacher-authenticated invitation app with its mail mock.
async fn course_with_teacher_app(
    pool: &sqlx::PgPool,
) -> (
    uuid::Uuid,
    axum::Router,
    std::sync::Arc<backend::services::invitations::mock::MockEmailLinkSender>,
) {
    let tenant = create_tenant(pool).await;
    let (teacher, fb_t, em_t) = create_user(pool).await;
    attach_membership(pool, tenant, teacher, "teacher").await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'Hashed', $3, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("hashed-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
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
    let app = build_test_app(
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
    (course, app, mock)
}

#[tokio::test]
async fn invite_token_is_hashed_at_rest() {
    let pool = pool().await;
    let (course, app, mock) = course_with_teacher_app(&pool).await;
    let invite_email = format!("hashed-{}@example.test", uuid::Uuid::new_v4());
    let (status, body) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/invitations"),
        Some(json!({ "email": invite_email, "role": "student" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let invitation_id: uuid::Uuid = body["invitation_id"].as_str().unwrap().parse().unwrap();
    let raw = mock.calls()[0].1.rsplit('/').next().unwrap().to_string();

    let stored: String = sqlx::query_scalar("SELECT token FROM course_invitations WHERE id = $1")
        .bind(invitation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_ne!(stored, raw, "raw token must never be stored");
    assert_eq!(
        stored,
        backend::services::invite_token::hash_invite_token(&raw)
    );

    let looked_up = backend::db::enrollments::lookup_invitation_bypass_rls(&pool, &raw)
        .await
        .unwrap()
        .expect("lookup by raw token finds the invitation");
    assert_eq!(looked_up.invitation_id, invitation_id);
}

// ---- Token-accept: POST /v1/invitations/accept-session ---------------------

const INVITE_SECRET: &str = "test-invite-session-secret";

fn accept_app(pool: &sqlx::PgPool, secret: Option<&str>) -> axum::Router {
    backend::handlers::invite_accept::router_for_tests(pool.clone(), secret.map(str::to_string))
}

async fn post_accept_session(
    app: &axum::Router,
    token: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    fire(
        app,
        "POST",
        "/v1/invitations/accept-session",
        Some(json!({ "token": token })),
    )
    .await
}

/// `GET /v1/me` behind the REAL auth middleware: Firebase verification fails
/// on a kid-less HS256 token without fetching JWKS, then the invite path runs.
async fn me_with_bearer(
    pool: &sqlx::PgPool,
    bearer: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    std::env::set_var("INVITE_SESSION_SECRET", INVITE_SECRET);
    let verifier = std::sync::Arc::new(backend::auth::verify::Verifier::new(
        backend::auth::jwks::JwksCache::new(
            "http://127.0.0.1:9/jwks",
            std::time::Duration::from_secs(60),
        ),
        "test-project",
        "https://securetoken.google.com/test-project",
    ));
    let app = axum::Router::new()
        .route("/v1/me", axum::routing::get(backend::handlers::me::me))
        .layer(axum::middleware::from_fn_with_state(
            backend::auth::middleware::AuthState {
                pool: pool.clone(),
                verifier,
                super_admins: Default::default(),
            },
            backend::auth::middleware::require_auth,
        ));
    let req = axum::http::Request::builder()
        .uri("/v1/me")
        .header("authorization", format!("Bearer {bearer}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn create_course_invite(pool: &sqlx::PgPool) -> (uuid::Uuid, String, String) {
    let (course, app, mock) = course_with_teacher_app(pool).await;
    let invite_email = format!("accept-{}@example.test", uuid::Uuid::new_v4());
    let (status, body) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/invitations"),
        Some(json!({ "email": invite_email, "role": "student" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let invitation_id = body["invitation_id"].as_str().unwrap().parse().unwrap();
    let raw = mock.calls()[0].1.rsplit('/').next().unwrap().to_string();
    (invitation_id, raw, invite_email)
}

/// The synthetic invite account (and what it was enrolled in) follows the
/// person to their real Firebase login even when claim-identity never ran:
/// a late claim, a closed tab, an expired invite session, or a Firebase
/// account that existed before the invitation.
#[tokio::test]
async fn first_firebase_login_relinks_the_invite_account() {
    let pool = pool().await;
    let (_, raw, invite_email) = create_course_invite(&pool).await;
    let (_, body) = post_accept_session(&accept_app(&pool, Some(INVITE_SECRET)), &raw).await;
    let session = body["session_token"].as_str().unwrap().to_string();
    let (status, me) = me_with_bearer(&pool, &session).await;
    assert_eq!(status, 200, "{me}");
    let synthetic_id = me["user_id"].as_str().unwrap().to_string();

    let real_uid = format!("fb-real-{}", uuid::Uuid::new_v4());
    let user = backend::auth::jit_provision::ensure_user(
        &pool,
        &backend::auth::verify::FirebaseClaims {
            sub: real_uid.clone(),
            email: Some(invite_email.clone()),
            email_verified: Some(true),
            name: None,
            picture: None,
            aud: "test-project".into(),
            iss: "https://securetoken.google.com/test-project".into(),
            exp: chrono::Utc::now().timestamp() + 3600,
            iat: chrono::Utc::now().timestamp(),
            auth_time: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        user.user_id.to_string(),
        synthetic_id,
        "same account, not a new one"
    );
    assert_eq!(user.firebase_uid, real_uid);
    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE lower(email::text) = lower($1)")
            .bind(&invite_email)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rows, 1, "no parallel account");
}

/// Once a real login owns the email, a still-valid invite session must stop
/// working instead of minting a fresh synthetic account.
#[tokio::test]
async fn invite_session_is_rejected_once_a_real_account_exists() {
    let pool = pool().await;
    let (_, raw, invite_email) = create_course_invite(&pool).await;
    let (_, body) = post_accept_session(&accept_app(&pool, Some(INVITE_SECRET)), &raw).await;
    let session = body["session_token"].as_str().unwrap().to_string();
    sqlx::query("INSERT INTO users (firebase_uid, email) VALUES ($1, $2)")
        .bind(format!("fb-{}", uuid::Uuid::new_v4()))
        .bind(&invite_email)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = me_with_bearer(&pool, &session).await;
    assert_eq!(status, 401, "{body}");
}

/// Course invitations created before token hashing hold the raw token; the
/// backfill hashes exactly those rows so their emailed links keep working.
#[tokio::test]
async fn legacy_raw_course_tokens_are_hashed_by_the_backfill() {
    let pool = pool().await;
    let (legacy_id, _, _) = create_course_invite(&pool).await;
    let (_, current_raw, _) = create_course_invite(&pool).await;
    let legacy_raw = backend::db::enrollments::generate_invitation_token();
    sqlx::query("UPDATE course_invitations SET token = $1 WHERE id = $2")
        .bind(&legacy_raw)
        .bind(legacy_id)
        .execute(&pool)
        .await
        .unwrap();

    sqlx::query("SELECT hash_legacy_course_invitation_tokens()")
        .execute(&pool)
        .await
        .unwrap();

    let legacy = backend::db::enrollments::lookup_invitation_bypass_rls(&pool, &legacy_raw)
        .await
        .unwrap()
        .expect("legacy link resolves after the backfill");
    assert_eq!(legacy.invitation_id, legacy_id);
    assert!(
        backend::db::enrollments::lookup_invitation_bypass_rls(&pool, &current_raw)
            .await
            .unwrap()
            .is_some(),
        "already-hashed rows are left alone"
    );
}

#[tokio::test]
async fn accept_session_mints_verified_session_for_course_invite() {
    let pool = pool().await;
    let (_, raw, invite_email) = create_course_invite(&pool).await;

    let (status, body) = post_accept_session(&accept_app(&pool, Some(INVITE_SECRET)), &raw).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["email"].as_str().unwrap(), invite_email);
    assert_eq!(body["invite_kind"], "course", "{body}");
    assert!(body.get("already_registered").is_none(), "{body}");
    let session = body["session_token"]
        .as_str()
        .expect("session_token")
        .to_string();

    let (status, me) = me_with_bearer(&pool, &session).await;
    assert_eq!(status, 200, "{me}");
    assert_eq!(me["email"].as_str().unwrap(), invite_email);
    assert!(me["firebase_uid"].as_str().unwrap().starts_with("invite-"));

    let (status, _) = me_with_bearer(&pool, "garbage").await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn accept_session_mints_for_member_and_parent_invites() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    let (student, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;
    attach_membership(&pool, tenant, student, "student").await;
    let app = accept_app(&pool, Some(INVITE_SECRET));

    let member_email = format!("member-{}@example.test", uuid::Uuid::new_v4());
    let member = match backend::db::member_invitations::create_invitation_with_seat_reservation(
        &pool,
        tenant,
        &member_email,
        "teacher",
        admin,
        None,
        true,
    )
    .await
    .unwrap()
    {
        backend::db::member_invitations::SeatReservationOutcome::Reserved(row) => row,
        other => panic!("{other:?}"),
    };
    let (status, body) = post_accept_session(&app, member.raw_token.as_deref().unwrap()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["email"].as_str().unwrap(), member_email);
    assert_eq!(body["invite_kind"], "member", "{body}");
    assert!(body["session_token"].is_string(), "{body}");

    let parent_email = format!("parent-{}@example.test", uuid::Uuid::new_v4());
    let parent = match backend::db::parent::create_invitation(
        &pool,
        tenant,
        &parent_email,
        student,
        None,
        admin,
    )
    .await
    .unwrap()
    {
        backend::db::parent::ParentInvitationReservationOutcome::Reserved(row) => row,
        other => panic!("{other:?}"),
    };
    let (status, body) = post_accept_session(&app, parent.raw_token.as_deref().unwrap()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["email"].as_str().unwrap(), parent_email);
    assert_eq!(body["invite_kind"], "parent", "{body}");
    assert!(body["session_token"].is_string(), "{body}");
}

#[tokio::test]
async fn accept_session_short_circuits_for_existing_account() {
    let pool = pool().await;
    let (_, raw, invite_email) = create_course_invite(&pool).await;
    let (existing, _, _) = create_user(&pool).await;
    sqlx::query("UPDATE users SET email = $1 WHERE id = $2")
        .bind(invite_email.to_uppercase())
        .bind(existing)
        .execute(&pool)
        .await
        .unwrap();

    let (status, body) = post_accept_session(&accept_app(&pool, Some(INVITE_SECRET)), &raw).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["already_registered"], true, "{body}");
    assert_eq!(body["email"].as_str().unwrap(), invite_email);
    assert!(body.get("session_token").is_none(), "{body}");
}

#[tokio::test]
async fn accept_session_rejects_unknown_expired_and_accepted() {
    let pool = pool().await;
    let app = accept_app(&pool, Some(INVITE_SECRET));

    let (status, _) = post_accept_session(&app, "not-a-real-token").await;
    assert_eq!(status, 404);

    let (expired_id, expired_raw, _) = create_course_invite(&pool).await;
    sqlx::query(
        "UPDATE course_invitations SET expires_at = now() - interval '1 day' WHERE id = $1",
    )
    .bind(expired_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, _) = post_accept_session(&app, &expired_raw).await;
    assert_eq!(status, 404);

    for final_status in ["accepted", "revoked"] {
        let (id, raw, _) = create_course_invite(&pool).await;
        sqlx::query("UPDATE course_invitations SET status = $1 WHERE id = $2")
            .bind(final_status)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, _) = post_accept_session(&app, &raw).await;
        assert_eq!(status, 404, "{final_status} invitation must not mint");
    }
}

#[tokio::test]
async fn accept_session_requires_secret() {
    let pool = pool().await;
    let (_, raw, _) = create_course_invite(&pool).await;
    let (status, body) = post_accept_session(&accept_app(&pool, None), &raw).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.get("session_token").is_none());
}

// ---- INVITE_TOKEN_ACCEPT: contextual course-invite emails ------------------

/// Tenant "Resonance Learning", teacher "Priya Sharma", course
/// "Class 10 Physics"; returns a teacher app using `mailer`.
async fn named_course_app(
    pool: &sqlx::PgPool,
    mailer: backend::services::invite_delivery::InviteMailer,
) -> (uuid::Uuid, axum::Router) {
    let tenant = create_tenant(pool).await;
    sqlx::query("UPDATE tenants SET name = 'Resonance Learning' WHERE id = $1")
        .bind(tenant)
        .execute(pool)
        .await
        .unwrap();
    let (teacher, fb_t, em_t) = create_user(pool).await;
    sqlx::query("UPDATE users SET display_name = 'Priya Sharma' WHERE id = $1")
        .bind(teacher)
        .execute(pool)
        .await
        .unwrap();
    attach_membership(pool, tenant, teacher, "teacher").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id, status)
         VALUES ($1, $2, 'Class 10 Physics', $3, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("physics-{}", uuid::Uuid::new_v4()))
    .bind(teacher)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
    )
    .bind(course)
    .bind(teacher)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let app = build_test_app(
        backend::handlers::enrollments::invitation_router_for_tests_with_mailer(
            pool.clone(),
            mailer,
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
    (course, app)
}

#[tokio::test]
async fn course_invite_sends_contextual_email_when_flag_on() {
    let pool = pool().await;
    let (mailer, link, notifier) = test_invite_mailer(true);
    let (course, app) = named_course_app(&pool, mailer).await;
    let invite_email = format!("ctx-{}@example.test", uuid::Uuid::new_v4());

    for (role, subject) in [
        (
            "student",
            "Priya Sharma invited you to join “Class 10 Physics” at Resonance Learning",
        ),
        (
            "ta",
            "Priya Sharma invited you to assist with “Class 10 Physics” at Resonance Learning",
        ),
    ] {
        let email = format!("{role}-{invite_email}");
        let (status, body) = fire(
            &app,
            "POST",
            &format!("/v1/courses/{course}/invitations"),
            Some(json!({ "email": email, "role": role })),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let (to, got_subject, html, text) = notifier.calls().last().unwrap().clone();
        assert_eq!(to, email);
        assert_eq!(got_subject, subject);
        assert!(html.contains("Resonance Learning") && html.contains("Priya Sharma"));
        assert!(text.contains("This invitation expires on"), "{text}");

        // The emailed token is the one accept-session redeems.
        let raw = accept_token_from(&text);
        let (status, body) = fire(
            &accept_app(&pool, Some(INVITE_SECRET)),
            "POST",
            "/v1/invitations/accept-session",
            Some(json!({ "token": raw })),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["email"].as_str().unwrap(), email);
    }
    assert!(
        link.calls().is_empty(),
        "no Firebase email-link when flag on"
    );
}

#[tokio::test]
async fn course_invite_uses_firebase_link_when_flag_off() {
    let pool = pool().await;
    let (mailer, link, notifier) = test_invite_mailer(false);
    let (course, app) = named_course_app(&pool, mailer).await;
    let email = format!("off-{}@example.test", uuid::Uuid::new_v4());
    let (status, body) = fire(
        &app,
        "POST",
        &format!("/v1/courses/{course}/invitations"),
        Some(json!({ "email": email, "role": "teacher" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let calls = link.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, email);
    assert!(calls[0]
        .1
        .starts_with("http://localhost:3000/accept-invite/"));
    assert!(
        notifier.calls().is_empty(),
        "no composed email when flag off"
    );
}
