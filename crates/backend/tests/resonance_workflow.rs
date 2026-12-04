//! Resonance workflow: organization profile, server-side role selection,
//! subjects and course publishing, student enrollment numbers, and
//! "enroll student in course" by enrollment number.
//!
//! Every test creates its own UUID-suffixed tenants and users, so the file can
//! run in parallel against one database.

mod fixtures;

use axum::http::StatusCode;
use fixtures::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Tenants only appear in `list_my_workspaces()` when billing allows access.
async fn activate_tenant(pool: &PgPool, tenant: Uuid) {
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, plan_id, status, overage_behavior)
         VALUES ($1, 'starter', 'active', 'block')
         ON CONFLICT (tenant_id) DO UPDATE SET status = 'active'",
    )
    .bind(tenant)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tenants SET status = 'active', ownership_initialized_at = now() WHERE id = $1",
    )
    .bind(tenant)
    .execute(pool)
    .await
    .unwrap();
}

/// A fresh, active organization with an owner.
async fn org_with_owner(pool: &PgPool) -> (Uuid, Uuid) {
    let tenant = create_tenant(pool).await;
    let (owner, _, _) = create_user(pool).await;
    attach_membership(pool, tenant, owner, "org_owner").await;
    activate_tenant(pool, tenant).await;
    (tenant, owner)
}

async fn member(pool: &PgPool, tenant: Uuid, role: &str) -> Uuid {
    let (user, _, _) = create_user(pool).await;
    attach_membership(pool, tenant, user, role).await;
    user
}

fn tenant_role(role: &str) -> core_types::TenantRole {
    role.parse().expect("known tenant role")
}

async fn stub(pool: &PgPool, user: Uuid, tenant: Option<Uuid>, role: Option<&str>) -> StubAuth {
    let (firebase_uid, email): (String, String) =
        sqlx::query_as("SELECT firebase_uid, email::text FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap();
    StubAuth {
        pool: pool.clone(),
        user_id: user,
        firebase_uid,
        email,
        tenant_id: tenant,
        tenant_role: role.map(tenant_role),
    }
}

async fn me_app(
    pool: &PgPool,
    user: Uuid,
    tenant: Option<Uuid>,
    role: Option<&str>,
) -> axum::Router {
    build_test_app(
        backend::handlers::me::organization_router_for_tests(pool.clone()),
        stub(pool, user, tenant, role).await,
    )
}

// ---------------------------------------------------------------------------
// Task 3 — organization profile and server-side role selection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn my_organization_returns_type_status_and_role() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = me_app(&pool, owner, Some(tenant), Some("org_owner")).await;

    let (status, body) = fire(&app, "GET", "/v1/me/organization", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tenant_id"], json!(tenant.to_string()));
    assert_eq!(body["organization_type"], json!("educational_institution"));
    assert_eq!(body["status"], json!("active"));
    assert_eq!(body["role"], json!("org_owner"));
    assert_eq!(body["enrollment_number"], Value::Null);
}

#[tokio::test]
async fn my_organization_without_workspace_is_not_found() {
    let pool = pool().await;
    let (loner, _, _) = create_user(&pool).await;
    let app = me_app(&pool, loner, None, None).await;

    let (status, _) = fire(&app, "GET", "/v1/me/organization", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn select_role_returns_matching_workspace() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let teacher = member(&pool, tenant, "teacher").await;

    let owner_app = me_app(&pool, owner, Some(tenant), Some("org_owner")).await;
    let (status, body) = fire(
        &owner_app,
        "POST",
        "/v1/me/select-role",
        Some(json!({ "role": "organization" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tenant_id"], json!(tenant.to_string()));
    assert_eq!(body["role"], json!("org_owner"));

    let teacher_app = me_app(&pool, teacher, Some(tenant), Some("teacher")).await;
    let (status, body) = fire(
        &teacher_app,
        "POST",
        "/v1/me/select-role",
        Some(json!({ "role": "teacher" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["role"], json!("teacher"));
}

#[tokio::test]
async fn select_role_mismatch_lists_actual_roles() {
    let pool = pool().await;
    let (tenant, _owner) = org_with_owner(&pool).await;
    let student = member(&pool, tenant, "student").await;

    let student_app = me_app(&pool, student, Some(tenant), Some("student")).await;
    let (status, body) = fire(
        &student_app,
        "POST",
        "/v1/me/select-role",
        Some(json!({ "role": "organization" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("role_mismatch"));
    assert_eq!(body["actual_roles"], json!(["student"]));

    let (loner, _, _) = create_user(&pool).await;
    let loner_app = me_app(&pool, loner, None, None).await;
    let (status, body) = fire(
        &loner_app,
        "POST",
        "/v1/me/select-role",
        Some(json!({ "role": "student" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["actual_roles"], json!([]));
}

#[tokio::test]
async fn organization_type_is_editable_and_validated() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let teacher = member(&pool, tenant, "teacher").await;
    let owner_app = build_test_app(
        backend::handlers::admin::tenant_settings_router_for_tests(pool.clone()),
        stub(&pool, owner, Some(tenant), Some("org_owner")).await,
    );

    let (status, body) = fire(&owner_app, "GET", "/v1/admin/tenant", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["organization_type"], json!("educational_institution"));

    let (status, body) = fire(
        &owner_app,
        "PATCH",
        "/v1/admin/tenant",
        Some(json!({ "organization_type": "coaching_centre" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["organization_type"], json!("coaching_centre"));

    let (status, _) = fire(
        &owner_app,
        "PATCH",
        "/v1/admin/tenant",
        Some(json!({ "organization_type": "school" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let teacher_app = build_test_app(
        backend::handlers::admin::tenant_settings_router_for_tests(pool.clone()),
        stub(&pool, teacher, Some(tenant), Some("teacher")).await,
    );
    let (status, _) = fire(
        &teacher_app,
        "PATCH",
        "/v1/admin/tenant",
        Some(json!({ "organization_type": "other" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn select_role_rejects_unknown_portal() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = me_app(&pool, owner, Some(tenant), Some("org_owner")).await;

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/me/select-role",
        Some(json!({ "role": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("invalid_portal_role"));
}

// ---------------------------------------------------------------------------
// Task 4 — subjects, course subject/teacher, draft/publish/unpublish
// ---------------------------------------------------------------------------

async fn courses_app(pool: &PgPool, user: Uuid, tenant: Uuid, role: &str) -> axum::Router {
    build_test_app(
        backend::handlers::courses::router_for_tests(pool.clone())
            .merge(backend::handlers::subjects::router_for_tests(pool.clone())),
        stub(pool, user, Some(tenant), Some(role)).await,
    )
}

async fn set_display_name(pool: &PgPool, user: Uuid, name: &str) {
    sqlx::query("UPDATE users SET display_name = $2 WHERE id = $1")
        .bind(user)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
}

async fn create_subject(app: &axum::Router, name: &str) -> String {
    let (status, body) = fire(app, "POST", "/v1/subjects", Some(json!({ "name": name }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn subject_create_is_idempotent_and_tenant_scoped() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = courses_app(&pool, owner, tenant, "org_owner").await;

    let first = create_subject(&app, "Physics").await;
    let again = create_subject(&app, "  physics ").await;
    assert_eq!(
        first, again,
        "same name (case/space-insensitive) reuses the subject"
    );

    let (status, body) = fire(&app, "GET", "/v1/subjects", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body[0]["name"], json!("Physics"));

    let (other_tenant, other_owner) = org_with_owner(&pool).await;
    let other_app = courses_app(&pool, other_owner, other_tenant, "org_owner").await;
    let (_, body) = fire(&other_app, "GET", "/v1/subjects", None).await;
    assert_eq!(body, json!([]), "subjects never leak across organizations");
}

#[tokio::test]
async fn student_cannot_create_subject() {
    let pool = pool().await;
    let (tenant, _owner) = org_with_owner(&pool).await;
    let student = member(&pool, tenant, "student").await;
    let app = courses_app(&pool, student, tenant, "student").await;

    let (status, _) = fire(
        &app,
        "POST",
        "/v1/subjects",
        Some(json!({ "name": "Maths" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn course_create_with_subject_teacher_and_publish() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let teacher = member(&pool, tenant, "teacher").await;
    set_display_name(&pool, teacher, "Tara Teacher").await;
    let app = courses_app(&pool, owner, tenant, "org_owner").await;
    let subject = create_subject(&app, "Physics").await;

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/courses",
        Some(json!({
            "title": "Mechanics 101",
            "description": "Motion and forces",
            "subject_id": subject,
            "teacher_user_id": teacher.to_string(),
            "status": "published",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("published"));
    assert_eq!(body["subject_id"], json!(subject));
    assert_eq!(body["subject_name"], json!("Physics"));
    assert!(
        body["teacher_names"]
            .as_array()
            .unwrap()
            .contains(&json!("Tara Teacher")),
        "{body}"
    );

    let teacher_app = courses_app(&pool, teacher, tenant, "teacher").await;
    let (status, list) = fire(&teacher_app, "GET", "/v1/courses", None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = list
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == body["id"])
        .expect("the assigned teacher sees the course");
    assert_eq!(listed["subject_name"], json!("Physics"));
}

#[tokio::test]
async fn status_transitions_publish_unpublish_republish() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = courses_app(&pool, owner, tenant, "org_owner").await;
    let (status, course) = fire(
        &app,
        "POST",
        "/v1/courses",
        Some(json!({ "title": "Draft course" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{course}");
    assert_eq!(course["status"], json!("draft"));
    let uri = format!("/v1/courses/{}", course["id"].as_str().unwrap());

    for (to, expected) in [
        ("published", StatusCode::OK),
        ("unpublished", StatusCode::OK),
        ("draft", StatusCode::BAD_REQUEST),
        ("published", StatusCode::OK),
    ] {
        let (status, body) = fire(&app, "PATCH", &uri, Some(json!({ "status": to }))).await;
        assert_eq!(status, expected, "-> {to}: {body}");
    }
    let (_, body) = fire(&app, "GET", &uri, None).await;
    assert_eq!(body["status"], json!("published"));
}

#[tokio::test]
async fn foreign_subject_and_non_teacher_are_rejected() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let student = member(&pool, tenant, "student").await;
    let app = courses_app(&pool, owner, tenant, "org_owner").await;

    let (other_tenant, other_owner) = org_with_owner(&pool).await;
    let other_app = courses_app(&pool, other_owner, other_tenant, "org_owner").await;
    let foreign_subject = create_subject(&other_app, "Chemistry").await;

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/courses",
        Some(json!({ "title": "Borrowed subject", "subject_id": foreign_subject })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("invalid_subject"),
        "{body}"
    );

    let (status, body) = fire(
        &app,
        "POST",
        "/v1/courses",
        Some(json!({ "title": "Student as teacher", "teacher_user_id": student.to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("invalid_teacher"),
        "{body}"
    );
}

// ---------------------------------------------------------------------------
// Task 5 — enrollment numbers on invitations and memberships
// ---------------------------------------------------------------------------

async fn members_app(pool: &PgPool, user: Uuid, tenant: Uuid, role: &str) -> axum::Router {
    build_test_app(
        backend::handlers::member_invitations::router_for_tests(
            pool.clone(),
            std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new()),
            "http://localhost:3000".into(),
        )
        .merge(backend::handlers::admin::membership_router_for_tests(
            pool.clone(),
        ))
        .merge(backend::handlers::org_enrollment::router_for_tests(
            pool.clone(),
        )),
        stub(pool, user, Some(tenant), Some(role)).await,
    )
}

fn unique_email(tag: &str) -> String {
    format!("{tag}-{}@example.test", Uuid::new_v4())
}

async fn invite(
    app: &axum::Router,
    email: &str,
    role: &str,
    number: Option<&str>,
) -> (StatusCode, Value) {
    let mut body = json!({ "email": email, "role": role });
    if let Some(number) = number {
        body["enrollment_number"] = json!(number);
    }
    fire(app, "POST", "/v1/admin/member-invitations", Some(body)).await
}

async fn set_number(app: &axum::Router, user: Uuid, number: Option<&str>) -> (StatusCode, Value) {
    fire(
        app,
        "PUT",
        &format!("/v1/admin/tenant/memberships/{user}/enrollment-number"),
        Some(json!({ "enrollment_number": number })),
    )
    .await
}

#[tokio::test]
async fn invite_student_with_number_and_list_shows_it() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = members_app(&pool, owner, tenant, "org_owner").await;
    let email = unique_email("stu");

    let (status, body) = invite(&app, &email, "student", Some(" RES-001 ")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enrollment_number"], json!("RES-001"));

    let (status, list) = fire(&app, "GET", "/v1/admin/member-invitations", None).await;
    assert_eq!(status, StatusCode::OK);
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["email"] == json!(email))
        .expect("invitation listed");
    assert_eq!(row["enrollment_number"], json!("RES-001"));
}

#[tokio::test]
async fn invite_teacher_with_number_is_rejected() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = members_app(&pool, owner, tenant, "org_owner").await;

    let (status, body) = invite(&app, &unique_email("tch"), "teacher", Some("T-1")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("enrollment_number_only_for_students"));
}

#[tokio::test]
async fn duplicate_number_on_invite_or_membership_conflicts() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = members_app(&pool, owner, tenant, "org_owner").await;

    // Invite vs invite (case-insensitive).
    let (status, _) = invite(&app, &unique_email("a"), "student", Some("RES-002")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = invite(&app, &unique_email("b"), "student", Some("res-002")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("enrollment_number_taken"));

    // Membership vs invite, and membership vs membership.
    let student = member(&pool, tenant, "student").await;
    let (status, body) = set_number(&app, student, Some("RES-003")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = invite(&app, &unique_email("c"), "student", Some("res-003")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let other = member(&pool, tenant, "student").await;
    let (status, body) = set_number(&app, other, Some("Res-003")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = set_number(&app, other, Some("RES-002")).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "pending invite already holds RES-002: {body}"
    );

    // The same number is fine in another organization.
    let (other_tenant, other_owner) = org_with_owner(&pool).await;
    let other_app = members_app(&pool, other_owner, other_tenant, "org_owner").await;
    let (status, body) = invite(&other_app, &unique_email("d"), "student", Some("RES-003")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn set_number_on_student_membership_and_clear_on_role_change() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = members_app(&pool, owner, tenant, "org_owner").await;
    let student = member(&pool, tenant, "student").await;
    let teacher = member(&pool, tenant, "teacher").await;

    let (status, body) = set_number(&app, student, Some("RES-004")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enrollment_number"], json!("RES-004"));

    let (status, body) = set_number(&app, teacher, Some("T-4")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("enrollment_number_only_for_students"));

    let (status, body) = set_number(&app, student, Some("bad number")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = fire(
        &app,
        "PATCH",
        &format!("/v1/admin/tenant/memberships/{student}"),
        Some(json!({ "role": "teacher" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let number: Option<String> = sqlx::query_scalar(
        "SELECT enrollment_number FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant)
    .bind(student)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        number, None,
        "number is cleared when the member stops being a student"
    );
}

#[tokio::test]
async fn teacher_cannot_set_enrollment_numbers() {
    let pool = pool().await;
    let (tenant, _owner) = org_with_owner(&pool).await;
    let teacher = member(&pool, tenant, "teacher").await;
    let student = member(&pool, tenant, "student").await;
    let app = members_app(&pool, teacher, tenant, "teacher").await;

    let (status, _) = set_number(&app, student, Some("RES-005")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

// ---------------------------------------------------------------------------
// Task 6 — enroll student in course by enrollment number
// ---------------------------------------------------------------------------

/// Owner-side app: courses, members, invitations and enrollments.
async fn org_app(pool: &PgPool, user: Uuid, tenant: Uuid, role: &str) -> axum::Router {
    build_test_app(
        backend::handlers::courses::router_for_tests(pool.clone())
            .merge(backend::handlers::member_invitations::router_for_tests(
                pool.clone(),
                std::sync::Arc::new(
                    backend::services::invitations::mock::MockEmailLinkSender::new(),
                ),
                "http://localhost:3000".into(),
            ))
            .merge(backend::handlers::admin::membership_router_for_tests(
                pool.clone(),
            ))
            .merge(backend::handlers::org_enrollment::router_for_tests(
                pool.clone(),
            )),
        stub(pool, user, Some(tenant), Some(role)).await,
    )
}

async fn create_course(app: &axum::Router, title: &str, status: &str) -> String {
    let (code, body) = fire(
        app,
        "POST",
        "/v1/courses",
        Some(json!({ "title": title, "status": status })),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn student_with_number(
    pool: &PgPool,
    app: &axum::Router,
    tenant: Uuid,
    number: &str,
) -> Uuid {
    let student = member(pool, tenant, "student").await;
    let (code, body) = set_number(app, student, Some(number)).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    student
}

async fn enroll(app: &axum::Router, course: &str, number: &str) -> (StatusCode, Value) {
    fire(
        app,
        "POST",
        "/v1/admin/enrollments",
        Some(json!({ "course_id": course, "enrollment_number": number })),
    )
    .await
}

fn error_text(body: &Value) -> String {
    body["error"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn enroll_by_number_enrolls_and_course_shows_for_student() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Algebra I", "published").await;
    let student = student_with_number(&pool, &app, tenant, "RES-001").await;

    let (code, body) = enroll(&app, &course, "RES-001").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("enrolled"));
    assert_eq!(body["enrollment_number"], json!("RES-001"));

    let student_app = me_app(&pool, student, Some(tenant), Some("student")).await;
    let (code, mine) = fire(&student_app, "GET", "/v1/me/courses", None).await;
    assert_eq!(code, StatusCode::OK, "{mine}");
    assert!(
        mine.as_array()
            .unwrap()
            .iter()
            .any(|c| c["course_id"] == json!(course)),
        "enrolled course appears for the student: {mine}"
    );
    let method: Option<String> = sqlx::query_scalar(
        "SELECT enrollment_method FROM course_memberships WHERE course_id = $1::uuid AND user_id = $2",
    )
    .bind(&course)
    .bind(student)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(method.as_deref(), Some("enrollment_number"));
}

#[tokio::test]
async fn enroll_twice_conflicts() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Geometry", "published").await;
    student_with_number(&pool, &app, tenant, "RES-011").await;

    assert_eq!(enroll(&app, &course, "RES-011").await.0, StatusCode::OK);
    let (code, body) = enroll(&app, &course, "RES-011").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(error_text(&body).contains("already_enrolled"), "{body}");
}

#[tokio::test]
async fn enroll_number_is_trimmed_and_case_insensitive() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Physics", "published").await;
    student_with_number(&pool, &app, tenant, "RES-021").await;

    let (code, body) = enroll(&app, &course, " res-021 ").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["enrollment_number"], json!("RES-021"));
}

#[tokio::test]
async fn draft_or_unpublished_course_is_not_enrollable() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    student_with_number(&pool, &app, tenant, "RES-031").await;

    let draft = create_course(&app, "Draft course", "draft").await;
    let (code, body) = enroll(&app, &draft, "RES-031").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(error_text(&body).contains("course_not_published"), "{body}");

    let unpublished = create_course(&app, "Paused course", "published").await;
    let (code, _) = fire(
        &app,
        "PATCH",
        &format!("/v1/courses/{unpublished}"),
        Some(json!({ "status": "unpublished" })),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, body) = enroll(&app, &unpublished, "RES-031").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(error_text(&body).contains("course_not_published"), "{body}");
}

#[tokio::test]
async fn number_from_other_org_is_not_found() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Chemistry", "published").await;

    let (other_tenant, other_owner) = org_with_owner(&pool).await;
    let other_app = org_app(&pool, other_owner, other_tenant, "org_owner").await;
    student_with_number(&pool, &other_app, other_tenant, "RES-041").await;

    let (code, body) = enroll(&app, &course, "RES-041").await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(error_text(&body).contains("student_not_found"), "{body}");
}

#[tokio::test]
async fn teacher_and_student_callers_are_forbidden() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Biology", "published").await;
    let student = student_with_number(&pool, &app, tenant, "RES-051").await;
    let teacher = member(&pool, tenant, "teacher").await;

    for (user, role) in [(teacher, "teacher"), (student, "student")] {
        let caller = org_app(&pool, user, tenant, role).await;
        let (code, _) = enroll(&caller, &course, "RES-051").await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{role} must not enroll");
        let (code, _) = fire(&caller, "GET", "/v1/admin/enrollments", None).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{role} must not read records");
    }
}

#[tokio::test]
async fn removed_student_is_re_enrolled() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "History", "published").await;
    let student = student_with_number(&pool, &app, tenant, "RES-061").await;
    assert_eq!(enroll(&app, &course, "RES-061").await.0, StatusCode::OK);
    sqlx::query(
        "UPDATE course_memberships SET status = 'removed' WHERE course_id = $1::uuid AND user_id = $2",
    )
    .bind(&course)
    .bind(student)
    .execute(&pool)
    .await
    .unwrap();

    let (code, body) = enroll(&app, &course, "RES-061").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("re_enrolled"));
}

/// Create the global user an invited person becomes on first sign-in and run
/// the JIT acceptance exactly as `ensure_user` does.
async fn sign_in_invited(pool: &PgPool, email: &str) -> (Uuid, i32) {
    let user: Uuid =
        sqlx::query_scalar("INSERT INTO users (firebase_uid, email) VALUES ($1, $2) RETURNING id")
            .bind(format!("fbuid-{}", Uuid::new_v4()))
            .bind(email)
            .fetch_one(pool)
            .await
            .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let accepted: i32 = sqlx::query_scalar("SELECT accept_tenant_invitations_for_email($1, $2)")
        .bind(user)
        .bind(email)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (user, accepted)
}

#[tokio::test]
async fn pending_invite_enrollment_materializes_on_acceptance() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Calculus", "published").await;
    let email = unique_email("invitee");
    let (code, body) = invite(&app, &email, "student", Some("RES-009")).await;
    assert_eq!(code, StatusCode::OK, "{body}");

    let (code, body) = enroll(&app, &course, "res-009").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("pending_sign_up"));
    assert_eq!(body["student_email"], json!(email));
    let (code, body) = enroll(&app, &course, "RES-009").await;
    assert_eq!(
        code,
        StatusCode::CONFLICT,
        "pending duplicates are refused: {body}"
    );

    let (code, records) = fire(&app, "GET", "/v1/admin/enrollments", None).await;
    assert_eq!(code, StatusCode::OK, "{records}");
    assert!(
        records
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["student_email"] == json!(email) && r["status"] == json!("pending_sign_up")),
        "{records}"
    );

    let (user, accepted) = sign_in_invited(&pool, &email).await;
    assert_eq!(accepted, 1);
    let (number, role): (Option<String>, String) = sqlx::query_as(
        "SELECT enrollment_number, role FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant)
    .bind(user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(number.as_deref(), Some("RES-009"));
    assert_eq!(role, "student");
    let (status, method): (String, Option<String>) = sqlx::query_as(
        "SELECT status, enrollment_method FROM course_memberships
          WHERE course_id = $1::uuid AND user_id = $2",
    )
    .bind(&course)
    .bind(user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "active");
    assert_eq!(method.as_deref(), Some("enrollment_number"));
    let leftover: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pending_course_enrollments WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(leftover, 0, "pending rows are consumed on acceptance");
}

#[tokio::test]
async fn acceptance_skips_taken_number_but_still_joins() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let email = unique_email("late");
    let (code, _) = invite(&app, &email, "student", Some("RES-010")).await;
    assert_eq!(code, StatusCode::OK);
    // Simulate the number being taken outside the API before the invitee signs in.
    let squatter = member(&pool, tenant, "student").await;
    sqlx::query(
        "UPDATE tenant_memberships SET enrollment_number = 'res-010' WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant)
    .bind(squatter)
    .execute(&pool)
    .await
    .unwrap();

    let (user, accepted) = sign_in_invited(&pool, &email).await;
    assert_eq!(accepted, 1, "sign-in still accepts the invitation");
    let number: Option<String> = sqlx::query_scalar(
        "SELECT enrollment_number FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant)
    .bind(user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(number, None);
}

#[tokio::test]
async fn records_list_enrolled_and_pending() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = org_app(&pool, owner, tenant, "org_owner").await;
    let course = create_course(&app, "Economics", "published").await;
    let other_course = create_course(&app, "Statistics", "published").await;
    student_with_number(&pool, &app, tenant, "RES-071").await;
    let email = unique_email("pending");
    assert_eq!(
        invite(&app, &email, "student", Some("RES-072")).await.0,
        StatusCode::OK
    );
    assert_eq!(enroll(&app, &course, "RES-071").await.0, StatusCode::OK);
    assert_eq!(enroll(&app, &course, "RES-072").await.0, StatusCode::OK);
    assert_eq!(
        enroll(&app, &other_course, "RES-071").await.0,
        StatusCode::OK
    );

    let (code, all) = fire(&app, "GET", "/v1/admin/enrollments", None).await;
    assert_eq!(code, StatusCode::OK, "{all}");
    assert_eq!(all.as_array().unwrap().len(), 3, "{all}");

    let (code, filtered) = fire(
        &app,
        "GET",
        &format!("/v1/admin/enrollments?course_id={course}"),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let rows = filtered.as_array().unwrap();
    assert_eq!(rows.len(), 2, "{filtered}");
    let statuses: Vec<&str> = rows.iter().map(|r| r["status"].as_str().unwrap()).collect();
    assert!(
        statuses.contains(&"active") && statuses.contains(&"pending_sign_up"),
        "{filtered}"
    );
    assert!(rows.iter().all(|r| r["course_title"] == json!("Economics")));
}

// ---------------------------------------------------------------------------
// Task 7 — only published courses accept new student enrollments, on every path
// ---------------------------------------------------------------------------

async fn enrollment_paths_app(
    pool: &PgPool,
    user: Uuid,
    tenant: Option<Uuid>,
    role: Option<&str>,
    sender: std::sync::Arc<backend::services::invitations::mock::MockEmailLinkSender>,
) -> axum::Router {
    build_test_app(
        backend::handlers::enrollments::router_for_tests(pool.clone())
            .merge(backend::handlers::enrollments::invitation_router_for_tests(
                pool.clone(),
                sender,
                "http://localhost:3000".into(),
            ))
            .merge(backend::handlers::courses::router_for_tests(pool.clone())),
        stub(pool, user, tenant, role).await,
    )
}

async fn user_with_email(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO users (firebase_uid, email) VALUES ($1, $2) RETURNING id")
        .bind(format!("fbuid-{}", Uuid::new_v4()))
        .bind(email)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn code_redeem_blocked_on_unpublished_course() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let sender =
        std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new());
    let owner_app = enrollment_paths_app(
        &pool,
        owner,
        Some(tenant),
        Some("org_owner"),
        sender.clone(),
    )
    .await;
    let course = create_course(&owner_app, "Coded course", "published").await;
    let (code, created) = fire(
        &owner_app,
        "POST",
        &format!("/v1/courses/{course}/codes"),
        Some(json!({})),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{created}");
    let enrollment_code = created["code"].as_str().unwrap().to_string();
    let (code, _) = fire(
        &owner_app,
        "PATCH",
        &format!("/v1/courses/{course}"),
        Some(json!({ "status": "unpublished" })),
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    let (learner, _, _) = create_user(&pool).await;
    let learner_app = enrollment_paths_app(&pool, learner, None, None, sender.clone()).await;
    let (code, body) = fire(
        &learner_app,
        "POST",
        "/v1/codes/redeem",
        Some(json!({ "code": enrollment_code })),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(error_text(&body).contains("course_not_published"), "{body}");

    let (code, _) = fire(
        &owner_app,
        "PATCH",
        &format!("/v1/courses/{course}"),
        Some(json!({ "status": "published" })),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, body) = fire(
        &learner_app,
        "POST",
        "/v1/codes/redeem",
        Some(json!({ "code": enrollment_code })),
    )
    .await;
    assert_eq!(
        code,
        StatusCode::OK,
        "republished course accepts the code again: {body}"
    );
}

#[tokio::test]
async fn course_invite_accept_blocked_for_student_on_draft() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let sender =
        std::sync::Arc::new(backend::services::invitations::mock::MockEmailLinkSender::new());
    let owner_app = enrollment_paths_app(
        &pool,
        owner,
        Some(tenant),
        Some("org_owner"),
        sender.clone(),
    )
    .await;
    let course = create_course(&owner_app, "Draft with invites", "draft").await;

    let student_email = unique_email("draft-student");
    let teacher_email = unique_email("draft-teacher");
    for (email, role) in [(&student_email, "student"), (&teacher_email, "teacher")] {
        let (code, body) = fire(
            &owner_app,
            "POST",
            &format!("/v1/courses/{course}/invitations"),
            Some(json!({ "email": email, "role": role })),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
    }
    let token_for = |email: &str| -> String {
        sender
            .calls()
            .iter()
            .find(|(to, _)| to == email)
            .map(|(_, url)| url.rsplit('/').next().unwrap().to_string())
            .expect("invite link sent")
    };

    let student = user_with_email(&pool, &student_email).await;
    let student_app = enrollment_paths_app(&pool, student, None, None, sender.clone()).await;
    let (code, body) = fire(
        &student_app,
        "POST",
        &format!("/v1/invitations/{}/accept", token_for(&student_email)),
        Some(json!({})),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(error_text(&body).contains("course_not_published"), "{body}");

    // Staff assignment is allowed while the course is still a draft.
    let teacher = user_with_email(&pool, &teacher_email).await;
    let teacher_app = enrollment_paths_app(&pool, teacher, None, None, sender.clone()).await;
    let (code, body) = fire(
        &teacher_app,
        "POST",
        &format!("/v1/invitations/{}/accept", token_for(&teacher_email)),
        Some(json!({})),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
}

// ---------------------------------------------------------------------------
// First name shown on the dashboards (saved once through the profile
// preferences endpoint)
// ---------------------------------------------------------------------------

async fn stored_first_name(pool: &PgPool, user: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT first_name FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn first_name_is_unset_until_saved_then_persists_the_first_word_only() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = me_app(&pool, owner, Some(tenant), Some("org_owner")).await;

    let (status, body) = fire(&app, "GET", "/v1/me/preferences", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["first_name"], Value::Null, "{body}");

    let (status, body) = fire(
        &app,
        "PATCH",
        "/v1/me/preferences",
        Some(json!({ "first_name": "  Shivam   Singh " })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["first_name"], json!("Shivam"));
    // Persisted on the user's profile row, not just echoed back.
    assert_eq!(
        stored_first_name(&pool, owner).await.as_deref(),
        Some("Shivam")
    );

    // Other preference changes leave it alone, and later reads return it.
    let (status, body) = fire(
        &app,
        "PATCH",
        "/v1/me/preferences",
        Some(json!({ "theme": "dark" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["first_name"], json!("Shivam"));
    let (_, body) = fire(&app, "GET", "/v1/me/preferences", None).await;
    assert_eq!(body["first_name"], json!("Shivam"));
}

#[tokio::test]
async fn first_name_rejects_blank_email_and_overlong_input() {
    let pool = pool().await;
    let (tenant, owner) = org_with_owner(&pool).await;
    let app = me_app(&pool, owner, Some(tenant), Some("org_owner")).await;

    let overlong = "x".repeat(41);
    for bad in ["", "   ", "shivam@example.com", overlong.as_str()] {
        let (status, body) = fire(
            &app,
            "PATCH",
            "/v1/me/preferences",
            Some(json!({ "first_name": bad })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
    }
    assert_eq!(stored_first_name(&pool, owner).await, None);
}
