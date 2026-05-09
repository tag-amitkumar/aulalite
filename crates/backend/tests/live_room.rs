// crates/backend/tests/live_room.rs
mod fixtures;

use fixtures::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;

async fn course_with_session(
    pool: &sqlx::PgPool,
    tenant: uuid::Uuid,
    teacher: uuid::Uuid,
    starts_at: chrono::DateTime<chrono::Utc>,
) -> (uuid::Uuid, uuid::Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx).await.unwrap();
    let course: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO courses (tenant_id, slug, title, owner_user_id)
         VALUES ($1, $2, 'C', $3) RETURNING id",
    ).bind(tenant).bind(format!("c-{}", uuid::Uuid::new_v4())).bind(teacher)
        .fetch_one(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role)
         VALUES ($1, $2, $3, 'teacher')",
    ).bind(course).bind(teacher).bind(tenant).execute(&mut *tx).await.unwrap();
    // live_sessions.series_id is NOT NULL — create a minimal series first
    let series: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO live_session_series
            (tenant_id, course_id, title, starts_at, duration_minutes,
             frequency, end_kind, primary_teacher_id)
         VALUES ($1, $2, 'S', $3, 60, 'none', 'open', $4)
         RETURNING id",
    ).bind(tenant).bind(course).bind(starts_at).bind(teacher)
        .fetch_one(&mut *tx).await.unwrap();
    let session: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO live_sessions (tenant_id, course_id, series_id, occurrence_index,
                                    title, status, starts_at, duration_minutes,
                                    primary_teacher_id, mode, recording_enabled,
                                    transport_mode)
         VALUES ($1, $2, $3, 0, 'L', 'scheduled', $4, 60, $5, 'lecture', false, 'webrtc')
         RETURNING id",
    ).bind(tenant).bind(course).bind(series).bind(starts_at).bind(teacher)
        .fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    (course, session)
}

#[tokio::test]
async fn go_live_happy_path() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let now = chrono::Utc::now();
    let (_course, session) = course_with_session(&pool, tenant, teacher, now).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(),
            mediamtx.clone(),
            signer,
            "http://localhost:8889".into(),
            "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(),
            user_id: teacher,
            firebase_uid: fb,
            email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );

    let (status, body) = fire(
        &app,
        "POST",
        &format!("/v1/sessions/{session}/go-live"),
        Some(json!({})),
    ).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["main_publish_url"].as_str().unwrap().contains("/whip"));
    assert!(body["publish_password"].as_str().unwrap().len() >= 32);
    assert_eq!(body["transport_mode"], "webrtc");

    let row: (String,) = sqlx::query_as(
        "SELECT status FROM live_sessions WHERE id = $1"
    ).bind(session).fetch_one(&pool).await.unwrap();
    assert_eq!(row.0, "live");
}

#[tokio::test]
async fn go_live_outside_window_returns_400() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let starts = chrono::Utc::now() + chrono::Duration::hours(5);
    let (_course, session) = course_with_session(&pool, tenant, teacher, starts).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );

    let (status, _) = fire(
        &app, "POST", &format!("/v1/sessions/{session}/go-live"), Some(json!({}))
    ).await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn go_live_by_non_teacher_returns_403() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb_s, em_s) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (_course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb_s, email: em_s,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );

    let (status, _) = fire(
        &app, "POST", &format!("/v1/sessions/{session}/go-live"), Some(json!({}))
    ).await;
    assert_eq!(status, 403);
}

async fn force_session_live(pool: &sqlx::PgPool, session_id: uuid::Uuid) {
    sqlx::query(
        "UPDATE live_sessions
            SET status = 'live',
                actual_started_at = now(),
                main_path = $2,
                publish_nonce = 'precomputed',
                publish_nonce_expires_at = now() + interval '1 hour'
          WHERE id = $1",
    ).bind(session_id).bind(format!("aula/x/y/{}", session_id.simple()))
    .execute(pool).await.unwrap();
}

#[tokio::test]
async fn end_class_happy_path() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    force_session_live(&pool, session).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );
    let (s, _) = fire(&app, "POST", &format!("/v1/sessions/{session}/end-class"), Some(json!({}))).await;
    assert_eq!(s, 200);
    let row: (String,) = sqlx::query_as(
        "SELECT status FROM live_sessions WHERE id = $1"
    ).bind(session).fetch_one(&pool).await.unwrap();
    assert_eq!(row.0, "ended");
}

#[tokio::test]
async fn end_class_idempotent() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    force_session_live(&pool, session).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );
    let (s1, _) = fire(&app, "POST", &format!("/v1/sessions/{session}/end-class"), Some(json!({}))).await;
    assert_eq!(s1, 200);
    let (s2, _) = fire(&app, "POST", &format!("/v1/sessions/{session}/end-class"), Some(json!({}))).await;
    assert_eq!(s2, 200);
}

#[tokio::test]
async fn join_returns_lobby_state_when_scheduled_in_window() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let starts = chrono::Utc::now() + chrono::Duration::minutes(2);
    let (course, session) = course_with_session(&pool, tenant, teacher, starts).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    let (s, body) = fire(&app, "POST", &format!("/v1/sessions/{session}/join"), Some(json!({}))).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["state"], "lobby");
    assert!(body["viewer_jwt"].is_null());
    assert!(body["main_url"].is_null());
}

#[tokio::test]
async fn join_returns_live_state_with_jwt_and_urls() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();
    force_session_live(&pool, session).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    let (s, body) = fire(&app, "POST", &format!("/v1/sessions/{session}/join"), Some(json!({}))).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["state"], "live");
    assert!(body["viewer_jwt"].as_str().unwrap().contains('.'));
    assert!(body["main_url"].as_str().unwrap().contains("/whep"));
    assert_eq!(body["transport_mode"], "webrtc");
}

#[tokio::test]
async fn join_by_non_member_returns_403() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (outsider, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, outsider, "student").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: outsider, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    let (s, _) = fire(&app, "POST", &format!("/v1/sessions/{session}/join"), Some(json!({}))).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn refresh_token_returns_new_jwt_for_live_session() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();
    force_session_live(&pool, session).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    let (s, body) = fire(&app, "POST", &format!("/v1/sessions/{session}/refresh-token"), Some(json!({}))).await;
    assert_eq!(s, 200, "{body}");
    assert!(body["viewer_jwt"].as_str().unwrap().contains('.'));
}

#[tokio::test]
async fn mediamtx_auth_publish_accepts_valid_nonce() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let plaintext = "test-publish-nonce-abc";
    let hash = backend::db::live_sessions::hash_nonce(plaintext);
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);
    sqlx::query(
        "UPDATE live_sessions
            SET status='live', actual_started_at=now(), main_path=$2,
                publish_nonce=$3, publish_nonce_expires_at = now() + interval '1 hour'
          WHERE id=$1",
    ).bind(session).bind(&main_path).bind(&hash).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "publish",
        "path": main_path,
        "ip": "127.0.0.1",
        "user": "teacher",
        "password": plaintext,
        "protocol": "webrtc",
        "query": ""
    }))).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn mediamtx_auth_publish_rejects_used_nonce() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let plaintext = "test-nonce-once";
    let hash = backend::db::live_sessions::hash_nonce(plaintext);
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);
    sqlx::query(
        "UPDATE live_sessions
            SET status='live', actual_started_at=now(), main_path=$2,
                publish_nonce=$3, publish_nonce_expires_at = now() + interval '1 hour'
          WHERE id=$1",
    ).bind(session).bind(&main_path).bind(&hash).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let body = json!({
        "action": "publish", "path": main_path, "ip": "127.0.0.1",
        "user": "teacher", "password": plaintext, "protocol": "webrtc", "query": ""
    });
    let (s1, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(body.clone())).await;
    assert_eq!(s1, 200);
    let (s2, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(body)).await;
    assert_eq!(s2, 403);
}

#[tokio::test]
async fn mediamtx_auth_publish_rejects_wrong_password() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let hash = backend::db::live_sessions::hash_nonce("the-real-nonce");
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);
    sqlx::query(
        "UPDATE live_sessions
            SET status='live', actual_started_at=now(), main_path=$2,
                publish_nonce=$3, publish_nonce_expires_at = now() + interval '1 hour'
          WHERE id=$1",
    ).bind(session).bind(&main_path).bind(&hash).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "publish", "path": main_path, "ip": "127.0.0.1",
        "user": "teacher", "password": "wrong", "protocol": "webrtc", "query": ""
    }))).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn sweep_auto_end_ends_overdue_sessions() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    // Force the session overdue: started 4 hours ago, 60-min duration, well past 30-min grace.
    sqlx::query(
        "UPDATE live_sessions
            SET status='live',
                actual_started_at = now() - interval '4 hours',
                main_path = 'aula/x/y/z'
          WHERE id=$1",
    ).bind(session).execute(&pool).await.unwrap();

    let ended = backend::db::live_sessions::sweep_auto_end(&pool).await.unwrap();
    assert!(ended.iter().any(|(id, _)| *id == session));

    let row: (String,) = sqlx::query_as("SELECT status FROM live_sessions WHERE id=$1")
        .bind(session).fetch_one(&pool).await.unwrap();
    assert_eq!(row.0, "ended");
}

#[tokio::test]
async fn sweep_auto_end_leaves_in_window_sessions_alone() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query(
        "UPDATE live_sessions
            SET status='live',
                actual_started_at = now() - interval '5 minutes',
                main_path = 'aula/x/y/z'
          WHERE id=$1",
    ).bind(session).execute(&pool).await.unwrap();

    let ended = backend::db::live_sessions::sweep_auto_end(&pool).await.unwrap();
    assert!(ended.iter().all(|(id, _)| *id != session));
}

#[tokio::test]
async fn mediamtx_auth_read_accepts_valid_jwt_in_password() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);

    let signer = backend::services::mediamtx::JwtSigner::new_ephemeral();
    let claims = backend::services::mediamtx::ViewerClaims {
        iss: "aulalite".into(),
        sub: uuid::Uuid::new_v4().to_string(),
        tnt: tenant.to_string(),
        mediamtx_permissions: vec![backend::services::mediamtx::MediaMtxPermission {
            action: "read".into(),
            path: main_path.clone(),
        }],
        exp: 0,
    };
    let token = signer.mint_viewer_jwt(claims, std::time::Duration::from_secs(900));

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer_arc = Arc::new(signer);
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer_arc,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "read",
        "path": main_path,
        "password": token,
    }))).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn mediamtx_auth_read_accepts_valid_jwt_in_query() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);

    let signer = backend::services::mediamtx::JwtSigner::new_ephemeral();
    let claims = backend::services::mediamtx::ViewerClaims {
        iss: "aulalite".into(),
        sub: uuid::Uuid::new_v4().to_string(),
        tnt: tenant.to_string(),
        mediamtx_permissions: vec![backend::services::mediamtx::MediaMtxPermission {
            action: "read".into(),
            path: main_path.clone(),
        }],
        exp: 0,
    };
    let token = signer.mint_viewer_jwt(claims, std::time::Duration::from_secs(900));

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer_arc = Arc::new(signer);
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer_arc,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "read",
        "path": main_path,
        "password": "",
        "query": format!("jwt={token}"),
    }))).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn mediamtx_auth_read_rejects_jwt_for_different_path() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let foreign_path = "aula/00000000000000000000000000000000/00000000000000000000000000000000/00000000000000000000000000000000".to_string();

    let signer = backend::services::mediamtx::JwtSigner::new_ephemeral();
    // JWT grants read on foreign_path; request is for the session's actual path.
    let claims = backend::services::mediamtx::ViewerClaims {
        iss: "aulalite".into(),
        sub: uuid::Uuid::new_v4().to_string(),
        tnt: tenant.to_string(),
        mediamtx_permissions: vec![backend::services::mediamtx::MediaMtxPermission {
            action: "read".into(),
            path: foreign_path,
        }],
        exp: 0,
    };
    let token = signer.mint_viewer_jwt(claims, std::time::Duration::from_secs(900));

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer_arc = Arc::new(signer);
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer_arc,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    // Request is for the legitimate main_path of THIS session, but JWT only
    // grants access to a different (foreign) path.
    let main_path = backend::services::mediamtx::path_for_session(tenant, course, session);
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "read",
        "path": main_path,
        "password": token,
    }))).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn mediamtx_auth_read_accepts_wildcard_jwt_for_student_path() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let signer = backend::services::mediamtx::JwtSigner::new_ephemeral();
    let claims = backend::services::mediamtx::ViewerClaims {
        iss: "aulalite".into(),
        sub: uuid::Uuid::new_v4().to_string(),
        tnt: tenant.to_string(),
        mediamtx_permissions: vec![backend::services::mediamtx::MediaMtxPermission {
            action: "read".into(),
            path: format!("aula/{}/{}/{}/student/*", tenant.simple(), course.simple(), session.simple()),
        }],
        exp: 0,
    };
    let token = signer.mint_viewer_jwt(claims, std::time::Duration::from_secs(900));

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer_arc = Arc::new(signer);
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer_arc,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let student_path = format!(
        "aula/{}/{}/{}/student/abcdef0123456789abcdef0123456789",
        tenant.simple(), course.simple(), session.simple()
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "read",
        "path": student_path,
        "password": token,
    }))).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn mediamtx_auth_publish_accepts_student_nonce_for_per_student_path() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    let (student, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;

    let plaintext = "student-publish-nonce-xyz";
    let hash = backend::db::live_sessions::hash_nonce(plaintext);
    let mut tx = pool.begin().await.unwrap();
    backend::db::live_room::set_student_publish_nonce(
        &mut tx, session, student, &hash,
        chrono::Utc::now() + chrono::Duration::hours(1),
    ).await.unwrap();
    tx.commit().await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app_no_auth(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
    );
    let student_path = format!(
        "aula/{}/{}/{}/student/{}",
        tenant.simple(), course.simple(), session.simple(), student.simple()
    );
    let (s, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "publish",
        "path": student_path,
        "password": plaintext,
    }))).await;
    assert_eq!(s, 200);
    // Second attempt with same nonce should be rejected (single-use).
    let (s2, _) = fire(&app, "POST", "/v1/mediamtx/auth/publish", Some(json!({
        "action": "publish",
        "path": student_path,
        "password": plaintext,
    }))).await;
    assert_eq!(s2, 403);
}

#[tokio::test]
async fn messages_route_returns_recent_first() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    for i in 0..3 {
        sqlx::query(
            "INSERT INTO live_room_messages (tenant_id, session_id, sender_user_id, body)
             VALUES ($1, $2, $3, $4)"
        ).bind(tenant).bind(session).bind(teacher).bind(format!("msg {i}"))
        .execute(&pool).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    );
    let (s, body) = fire(&app, "GET", &format!("/v1/sessions/{session}/messages?limit=10"), None).await;
    assert_eq!(s, 200, "{body}");
    let arr = body["messages"].as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0]["body"], "msg 2");
    assert_eq!(arr[2]["body"], "msg 0");
}

#[tokio::test]
async fn socket_upgrade_rejected_for_kicked_user() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();

    // Pre-kick the student via DB (simulating a previous kick).
    let mut tx = pool.begin().await.unwrap();
    backend::db::live_room::insert_kick(&mut tx, tenant, session, student, teacher).await.unwrap();
    tx.commit().await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    // GET without WebSocket upgrade headers — backend should still reject because of kick.
    let (s, _) = fire(&app, "GET", &format!("/v1/sessions/{session}/socket"), None).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn messages_route_403_for_non_member() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (outsider, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, outsider, "student").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let app = build_test_app(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: outsider, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    );
    let (s, _) = fire(&app, "GET", &format!("/v1/sessions/{session}/messages"), None).await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn socket_chat_message_persists_and_broadcasts() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let addr = bind_test_server(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    ).await;

    let ws_url = format!("ws://{addr}/v1/sessions/{session}/socket");
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let send = serde_json::json!({"type": "chat", "body": "hello world"}).to_string();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(send)).await.unwrap();

    let mut got_chat = false;
    for _ in 0..5 {
        match tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "chat" && v["body"] == "hello world" {
                    got_chat = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(got_chat, "expected own chat message to broadcast back");

    let row: (String,) = sqlx::query_as(
        "SELECT body FROM live_room_messages WHERE session_id = $1"
    ).bind(session).fetch_one(&pool).await.unwrap();
    assert_eq!(row.0, "hello world");
}

#[tokio::test]
async fn socket_chat_delete_by_teacher_succeeds() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let msg_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO live_room_messages (tenant_id, session_id, sender_user_id, body)
         VALUES ($1, $2, $3, 'gone soon') RETURNING id"
    ).bind(tenant).bind(session).bind(teacher).fetch_one(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let addr = bind_test_server(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    ).await;

    let ws_url = format!("ws://{addr}/v1/sessions/{session}/socket");
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let payload = serde_json::json!({"type": "delete_message", "message_id": msg_id}).to_string();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(payload)).await.unwrap();

    let mut deleted = false;
    for _ in 0..5 {
        match tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "chat_deleted" && v["id"] == msg_id.to_string() {
                    deleted = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(deleted);

    let r: (Option<chrono::DateTime<chrono::Utc>>,) = sqlx::query_as(
        "SELECT deleted_at FROM live_room_messages WHERE id = $1"
    ).bind(msg_id).fetch_one(&pool).await.unwrap();
    assert!(r.0.is_some());
}

#[tokio::test]
async fn socket_hand_raise_appends_to_queue_and_broadcasts() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let addr = bind_test_server(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: student, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Student),
        },
    ).await;
    let ws_url = format!("ws://{addr}/v1/sessions/{session}/socket");
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let payload = serde_json::json!({"type": "hand_raise", "raise": true}).to_string();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(payload)).await.unwrap();

    let mut got = false;
    for _ in 0..5 {
        match tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "hand_raise_changed" && v["raised"] == true {
                    got = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(got);
}

#[tokio::test]
async fn socket_accept_hand_promotes_with_publish_credentials() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb_t, em_t) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, fb_s, em_s) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());

    // SHARED broker so teacher and student see each other's events.
    let shared_broker: Arc<dyn backend::services::live_room::LiveRoomBroker> =
        Arc::new(backend::services::live_room::MockLiveRoomBroker::new());

    let teacher_router = backend::handlers::live_sessions::live_room_router_for_tests_with_broker(
        pool.clone(), mediamtx.clone(), signer.clone(),
        "http://localhost:8889".into(), "http://localhost:8888".into(),
        shared_broker.clone(),
    );
    let student_router = backend::handlers::live_sessions::live_room_router_for_tests_with_broker(
        pool.clone(), mediamtx, signer,
        "http://localhost:8889".into(), "http://localhost:8888".into(),
        shared_broker,
    );

    let teacher_addr = bind_test_server(teacher_router, StubAuth {
        pool: pool.clone(), user_id: teacher, firebase_uid: fb_t, email: em_t,
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Teacher),
    }).await;
    let student_addr = bind_test_server(student_router, StubAuth {
        pool: pool.clone(), user_id: student, firebase_uid: fb_s, email: em_s,
        tenant_id: Some(tenant),
        tenant_role: Some(core_types::TenantRole::Student),
    }).await;

    let (mut t_ws, _) = tokio_tungstenite::connect_async(format!("ws://{teacher_addr}/v1/sessions/{session}/socket")).await.unwrap();
    let (mut s_ws, _) = tokio_tungstenite::connect_async(format!("ws://{student_addr}/v1/sessions/{session}/socket")).await.unwrap();

    // Give both sockets a moment to subscribe.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Teacher sends accept_hand for the student.
    let payload = serde_json::json!({"type": "accept_hand", "user_id": student}).to_string();
    t_ws.send(tokio_tungstenite::tungstenite::Message::Text(payload)).await.unwrap();

    // Student receives Promoted (direct).
    let mut got = false;
    for _ in 0..15 {
        match tokio::time::timeout(std::time::Duration::from_secs(3), s_ws.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "promoted" {
                    assert!(v["publish_url"].as_str().unwrap().contains("/student/"));
                    assert!(v["publish_password"].as_str().unwrap().len() >= 24);
                    got = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(got, "student should receive Promoted event");
}

#[tokio::test]
async fn socket_kick_inserts_audit_row_and_blocks_rejoin() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb_t, em_t) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (student, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let (course, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;
    sqlx::query("INSERT INTO course_memberships (course_id, user_id, tenant_id, role) VALUES ($1,$2,$3,'student')")
        .bind(course).bind(student).bind(tenant).execute(&pool).await.unwrap();

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let teacher_addr = bind_test_server(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb_t, email: em_t,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    ).await;
    let (mut t_ws, _) = tokio_tungstenite::connect_async(
        format!("ws://{teacher_addr}/v1/sessions/{session}/socket")
    ).await.unwrap();
    t_ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({"type": "kick", "user_id": student}).to_string()
    )).await.unwrap();
    // Give it time to process.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let exists: (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM live_room_kicks WHERE session_id=$1 AND user_id=$2)"
    ).bind(session).bind(student).fetch_one(&pool).await.unwrap();
    assert!(exists.0);
}

#[tokio::test]
async fn presence_evict_stale_helper_decrements_count() {
    let broker = backend::services::live_room::MockLiveRoomBroker::new();
    let session_id = uuid::Uuid::new_v4();
    backend::services::live_room::LiveRoomBroker::presence_join(&broker, session_id,
        backend::services::live_room::PresenceEntry {
            user_id: uuid::Uuid::new_v4(),
            display_name: "stale".into(),
            role: "student".into(),
            last_seen_ms: 100,
        }
    ).await.unwrap();
    let evicted = backend::services::live_room::LiveRoomBroker::presence_evict_stale(
        &broker, session_id, 1_000_000_000_000,
    ).await.unwrap();
    assert_eq!(evicted, 1);
}

#[tokio::test]
async fn chat_prune_older_than_removes_old_messages() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    sqlx::query(
        "INSERT INTO live_room_messages (tenant_id, session_id, sender_user_id, body, created_at)
         VALUES ($1, $2, $3, 'old', now() - interval '100 days')"
    ).bind(tenant).bind(session).bind(teacher).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO live_room_messages (tenant_id, session_id, sender_user_id, body)
         VALUES ($1, $2, $3, 'fresh')"
    ).bind(tenant).bind(session).bind(teacher).execute(&pool).await.unwrap();

    let pruned = backend::db::live_room::prune_older_than(&pool, 90).await.unwrap();
    assert!(pruned >= 1);

    let remaining: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM live_room_messages WHERE session_id = $1"
    ).bind(session).fetch_one(&pool).await.unwrap();
    assert_eq!(remaining.0, 1);
}

#[tokio::test]
async fn socket_chat_rate_limit_drops_excess() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session(&pool, tenant, teacher, chrono::Utc::now()).await;

    let mediamtx = Arc::new(backend::services::mediamtx::MockMediaMtxClient::new());
    let signer = Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral());
    let addr = bind_test_server(
        backend::handlers::live_sessions::live_room_router_for_tests(
            pool.clone(), mediamtx, signer,
            "http://localhost:8889".into(), "http://localhost:8888".into(),
        ),
        StubAuth {
            pool: pool.clone(), user_id: teacher, firebase_uid: fb, email: em,
            tenant_id: Some(tenant),
            tenant_role: Some(core_types::TenantRole::Teacher),
        },
    ).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(
        format!("ws://{addr}/v1/sessions/{session}/socket")
    ).await.unwrap();

    // Send 5 chat messages back-to-back; expect at least one rate_limited reply.
    for i in 0..5 {
        let payload = serde_json::json!({"type": "chat", "body": format!("msg {i}")}).to_string();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(payload)).await.unwrap();
    }

    let mut rate_limited = false;
    for _ in 0..15 {
        match tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                if t.contains("\"type\":\"rate_limited\"") {
                    rate_limited = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(rate_limited, "expected at least one rate_limited reply");
}

