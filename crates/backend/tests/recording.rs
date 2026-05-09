// crates/backend/tests/recording.rs
mod fixtures;

use fixtures::*;
use serde_json::json;
use std::sync::Arc;

async fn course_with_session_recording_enabled(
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
    let series: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO live_session_series (tenant_id, course_id, title, starts_at,
                                          duration_minutes, frequency, end_kind,
                                          transport_mode, primary_teacher_id, recording_enabled)
         VALUES ($1, $2, 'S', $3, 60, 'none', 'open', 'webrtc', $4, true)
         RETURNING id",
    ).bind(tenant).bind(course).bind(starts_at).bind(teacher).fetch_one(&mut *tx).await.unwrap();
    let session: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO live_sessions (tenant_id, course_id, series_id, occurrence_index, title,
                                    status, starts_at, duration_minutes, primary_teacher_id, mode,
                                    recording_enabled, transport_mode)
         VALUES ($1, $2, $3, 0, 'L', 'scheduled', $4, 60, $5, 'lecture', true, 'webrtc')
         RETURNING id",
    ).bind(tenant).bind(course).bind(series).bind(starts_at).bind(teacher)
        .fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    (course, session)
}

#[tokio::test]
async fn recording_route_returns_404_when_no_recording() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session_recording_enabled(&pool, tenant, teacher, chrono::Utc::now()).await;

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
    let (s, _) = fire(&app, "GET", &format!("/v1/sessions/{session}/recording"), None).await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn recording_route_returns_processing_state_when_pending() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (teacher, fb, em) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;
    let (_, session) = course_with_session_recording_enabled(&pool, tenant, teacher, chrono::Utc::now()).await;

    sqlx::query(
        "INSERT INTO recordings (tenant_id, session_id, started_at, ended_at, duration_seconds)
         VALUES ($1, $2, now() - interval '10 minutes', now() - interval '5 minutes', 300)"
    ).bind(tenant).bind(session).execute(&pool).await.unwrap();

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
    let (s, body) = fire(&app, "GET", &format!("/v1/sessions/{session}/recording"), None).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["processing_status"], "pending");
    assert!(body["playback_url"].is_null());
}
