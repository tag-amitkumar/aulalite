// crates/backend/src/handlers/org_enrollment.rs
//! Organization-side student enrollment:
//! * `PUT /v1/admin/tenant/memberships/{user_id}/enrollment-number` — set or
//!   clear a student's organization-entered enrollment number.
//! * `POST /v1/admin/enrollments` — enroll a student in a PUBLISHED course by
//!   enrollment number (an invited student who has not signed up yet is
//!   enrolled on first sign-in).
//! * `GET /v1/admin/enrollments?course_id=` — enrollment records.
//!
//! Organization admins only (`MembersManage`); every check runs on the server
//! inside one tenant-locked transaction.

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::db::org_enrollment::EnrollmentRecordRow;
use crate::error::ApiError;
use crate::handlers::admin::MembershipDto;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct SetEnrollmentNumberBody {
    /// `null` clears the number.
    pub enrollment_number: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EnrollByNumberBody {
    pub course_id: Uuid,
    pub enrollment_number: String,
}

#[derive(Debug, Serialize)]
pub struct EnrollmentResultDto {
    pub course_id: Uuid,
    pub course_title: String,
    pub enrollment_number: String,
    pub student_name: Option<String>,
    pub student_email: String,
    /// `enrolled`, `re_enrolled` or `pending_sign_up`.
    pub state: &'static str,
}

#[derive(Debug, Deserialize)]
pub struct RecordsQuery {
    pub course_id: Option<Uuid>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/admin/tenant/memberships/{user_id}/enrollment-number",
            routing::put(set_number),
        )
        .route("/v1/admin/enrollments", routing::post(enroll).get(records))
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route(
            "/v1/admin/tenant/memberships/{user_id}/enrollment-number",
            routing::put(set_number_t),
        )
        .route(
            "/v1/admin/enrollments",
            routing::post(enroll_t).get(records_t),
        )
        .with_state(TestState { pool })
}

async fn enroll(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<EnrollByNumberBody>,
) -> Result<Json<EnrollmentResultDto>, ApiError> {
    enroll_inner(&state.pool, &ctx, body).await
}

async fn enroll_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<EnrollByNumberBody>,
) -> Result<Json<EnrollmentResultDto>, ApiError> {
    enroll_inner(&state.pool, &ctx, body).await
}

async fn records(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RecordsQuery>,
) -> Result<Json<Vec<EnrollmentRecordRow>>, ApiError> {
    records_inner(&state.pool, &ctx, q).await
}

async fn records_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RecordsQuery>,
) -> Result<Json<Vec<EnrollmentRecordRow>>, ApiError> {
    records_inner(&state.pool, &ctx, q).await
}

async fn enroll_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    body: EnrollByNumberBody,
) -> Result<Json<EnrollmentResultDto>, ApiError> {
    if !ctx.can_manage_members() {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let number = crate::services::validate::normalize_enrollment_number(&body.enrollment_number)
        .map_err(|code| ApiError::Validation(code.into()))?;

    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(internal)?;
    // Same ordering contract as every other seat/enrollment path: tenant
    // first, then the flow-specific rows.
    db::seats::lock_tenant_for_seat_mutation(&mut tx, tenant_id)
        .await
        .map_err(internal)?;
    let (course_status, course_title) =
        db::org_enrollment::course_for_enrollment(&mut tx, tenant_id, body.course_id)
            .await
            .map_err(internal)?
            .ok_or(ApiError::CourseNotFound)?;
    if course_status != "published" {
        return Err(ApiError::Conflict("course_not_published".into()));
    }

    let (state, student_user_id, student_name, student_email, stored_number) =
        match db::org_enrollment::student_by_number(&mut tx, tenant_id, &number)
            .await
            .map_err(internal)?
        {
            Some(student) => {
                if student.status != "active" {
                    return Err(ApiError::Conflict("student_suspended".into()));
                }
                let state = match db::org_enrollment::course_membership_state(
                    &mut tx,
                    body.course_id,
                    student.user_id,
                )
                .await
                .map_err(internal)?
                {
                    Some((role, status)) if status == "active" => {
                        return Err(ApiError::Conflict(if role == "student" {
                            "already_enrolled".into()
                        } else {
                            "already_course_staff".into()
                        }));
                    }
                    Some(_) => {
                        db::org_enrollment::reactivate_enrollment(
                            &mut tx,
                            body.course_id,
                            student.user_id,
                            ctx.user_id,
                        )
                        .await
                        .map_err(internal)?;
                        "re_enrolled"
                    }
                    None => {
                        db::org_enrollment::insert_enrollment(
                            &mut tx,
                            tenant_id,
                            body.course_id,
                            student.user_id,
                            ctx.user_id,
                        )
                        .await
                        .map_err(|e| {
                            if db::org_enrollment::is_unique_violation(&e) {
                                ApiError::Conflict("already_enrolled".into())
                            } else {
                                internal(e)
                            }
                        })?;
                        "enrolled"
                    }
                };
                (
                    state,
                    Some(student.user_id),
                    student.display_name,
                    student.email,
                    student.enrollment_number,
                )
            }
            None => {
                let (invitation_id, email, stored_number) =
                    db::org_enrollment::pending_invitation_by_number(&mut tx, tenant_id, &number)
                        .await
                        .map_err(internal)?
                        .ok_or_else(|| ApiError::Validation("student_not_found".into()))?;
                let inserted = db::org_enrollment::insert_pending_enrollment(
                    &mut tx,
                    tenant_id,
                    invitation_id,
                    body.course_id,
                    ctx.user_id,
                )
                .await
                .map_err(internal)?;
                if !inserted {
                    return Err(ApiError::Conflict("already_enrolled".into()));
                }
                ("pending_sign_up", None, None, email, stored_number)
            }
        };

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.enroll_by_number",
        "course",
        body.course_id,
        Some(serde_json::json!({
            "enrollment_number": stored_number,
            "state": state,
            "student_user_id": student_user_id,
        })),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(Json(EnrollmentResultDto {
        course_id: body.course_id,
        course_title,
        enrollment_number: stored_number,
        student_name,
        student_email,
        state,
    }))
}

async fn records_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    q: RecordsQuery,
) -> Result<Json<Vec<EnrollmentRecordRow>>, ApiError> {
    if !ctx.can_manage_members() {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(internal)?;
    let rows = db::org_enrollment::list_records(&mut tx, tenant_id, q.course_id)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn set_number(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(user_id): Path<Uuid>,
    Json(body): Json<SetEnrollmentNumberBody>,
) -> Result<Json<MembershipDto>, ApiError> {
    set_number_inner(&state.pool, &ctx, user_id, body).await
}

async fn set_number_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(user_id): Path<Uuid>,
    Json(body): Json<SetEnrollmentNumberBody>,
) -> Result<Json<MembershipDto>, ApiError> {
    set_number_inner(&state.pool, &ctx, user_id, body).await
}

fn internal(e: sqlx::Error) -> ApiError {
    ApiError::Internal(e.to_string())
}

async fn set_number_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    user_id: Uuid,
    body: SetEnrollmentNumberBody,
) -> Result<Json<MembershipDto>, ApiError> {
    if !ctx.can_manage_members() {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let number = match body.enrollment_number.as_deref() {
        Some(raw) => Some(
            crate::services::validate::normalize_enrollment_number(raw)
                .map_err(|code| ApiError::Validation(code.into()))?,
        ),
        None => None,
    };

    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(internal)?;
    db::seats::lock_tenant_for_seat_mutation(&mut tx, tenant_id)
        .await
        .map_err(internal)?;
    let (role, _status) = db::org_enrollment::lock_membership(&mut tx, tenant_id, user_id)
        .await
        .map_err(internal)?
        .ok_or(ApiError::NotFound)?;
    if role != "student" {
        return Err(ApiError::Conflict(
            "enrollment_number_only_for_students".into(),
        ));
    }
    if let Some(number) = number.as_deref() {
        if db::org_enrollment::number_in_use(&mut tx, tenant_id, number, Some(user_id))
            .await
            .map_err(internal)?
        {
            return Err(ApiError::Conflict("enrollment_number_taken".into()));
        }
    }
    let row =
        db::org_enrollment::set_enrollment_number(&mut tx, tenant_id, user_id, number.as_deref())
            .await
            .map_err(|e| {
                if db::org_enrollment::is_unique_violation(&e) {
                    ApiError::Conflict("enrollment_number_taken".into())
                } else {
                    internal(e)
                }
            })?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "tenant_membership.enrollment_number.set",
        "user",
        user_id,
        Some(serde_json::json!({ "enrollment_number": row.enrollment_number })),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(Json(MembershipDto {
        user_id: row.user_id,
        email: row.email,
        display_name: row.display_name,
        role: row.role,
        status: row.status,
        joined_at: row.joined_at,
        enrollment_number: row.enrollment_number,
    }))
}
