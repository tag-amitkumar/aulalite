use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::validate::PortalRole;
use crate::AppState;

/// The caller's active organization as shown on every role's dashboard. The
/// enrollment number is the caller's own (students), never anyone else's.
#[derive(Debug, Serialize)]
pub struct MyOrganizationDto {
    pub tenant_id: Uuid,
    pub name: String,
    pub slug: String,
    pub status: String,
    pub organization_type: String,
    pub role: String,
    pub enrollment_number: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SelectRoleBody {
    pub role: String,
}

#[derive(Debug, Serialize)]
pub struct SelectedRoleDto {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub role: String,
}

pub async fn my_organization(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyOrganizationDto>, ApiError> {
    my_organization_inner(&state.pool, &ctx).await
}

/// `POST /v1/me/select-role` — validate the sign-in portal the user chose
/// (teacher / student / organization) against their real, active memberships.
pub async fn select_role(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SelectRoleBody>,
) -> Result<Response, ApiError> {
    select_role_inner(&state.pool, &ctx, body).await
}

#[derive(Clone)]
struct OrganizationTestState {
    pool: PgPool,
}

// ---- POST /v1/me/claim-identity (token-accept, durable identity) ----------

/// State for the claim-identity relink: the pool plus the Firebase ID-token
/// verifier for the token in the request body.
#[derive(Clone)]
pub struct ClaimIdentityState {
    pub pool: PgPool,
    pub verifier: std::sync::Arc<dyn crate::auth::verify::IdTokenVerifier>,
}

#[derive(Debug, Deserialize)]
pub struct ClaimIdentityRequest {
    pub firebase_id_token: String,
}

/// Authenticated route (mount inside `require_auth`), state baked in so it
/// merges into any router.
pub fn claim_identity_routes<S>(state: ClaimIdentityState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/v1/me/claim-identity", routing::post(claim_identity))
        .with_state(state)
}

#[doc(hidden)]
pub fn claim_identity_router_for_tests(
    pool: PgPool,
    verifier: std::sync::Arc<dyn crate::auth::verify::IdTokenVerifier>,
) -> Router {
    claim_identity_routes(ClaimIdentityState { pool, verifier })
}

fn claim_error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(serde_json::json!({ "error": code }))).into_response()
}

/// Relink an invite identity (synthetic `invite-…` uid, created by an invite
/// session) to the invitee's real Firebase account, so later sign-ins with
/// that account land on the same user row and keep every enrollment.
///
/// Guards: the caller must be an invite identity; the Firebase token must
/// verify, carry `email_verified == true`, and name the caller's email; and
/// no other user row may already hold the real uid (never merged silently).
pub async fn claim_identity(
    State(state): State<ClaimIdentityState>,
    Extension(ctx): Extension<RequestContext>,
    Json(req): Json<ClaimIdentityRequest>,
) -> Result<Response, ApiError> {
    if !ctx.firebase_uid.starts_with("invite-") {
        return Ok(claim_error(
            StatusCode::BAD_REQUEST,
            "not_an_invite_identity",
        ));
    }
    let Ok(claims) = state.verifier.verify_id_token(&req.firebase_id_token).await else {
        return Ok(claim_error(
            StatusCode::UNAUTHORIZED,
            "invalid_firebase_token",
        ));
    };
    if claims.email_verified != Some(true) {
        return Ok(claim_error(
            StatusCode::UNAUTHORIZED,
            "email_verification_required",
        ));
    }
    let same_email = claims
        .email
        .as_deref()
        .is_some_and(|e| e.trim().eq_ignore_ascii_case(ctx.email.trim()));
    if !same_email {
        return Ok(claim_error(StatusCode::BAD_REQUEST, "email_mismatch"));
    }
    if claims.sub.starts_with("invite-") || claims.sub.is_empty() {
        return Ok(claim_error(StatusCode::BAD_REQUEST, "invalid_firebase_uid"));
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE firebase_uid = $1 AND id <> $2)",
    )
    .bind(&claims.sub)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if taken {
        return Ok(claim_error(StatusCode::CONFLICT, "identity_conflict"));
    }
    let relinked =
        sqlx::query("UPDATE users SET firebase_uid = $1 WHERE id = $2 AND firebase_uid = $3")
            .bind(&claims.sub)
            .bind(ctx.user_id)
            .bind(&ctx.firebase_uid)
            .execute(&mut *tx)
            .await;
    match relinked {
        Ok(done) if done.rows_affected() == 1 => {}
        // Lost a race (row already relinked) or the unique index on
        // firebase_uid fired: same outcome as a pre-existing holder.
        Ok(_) => return Ok(claim_error(StatusCode::CONFLICT, "identity_conflict")),
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
            return Ok(claim_error(StatusCode::CONFLICT, "identity_conflict"));
        }
        Err(e) => return Err(ApiError::Internal(e.to_string())),
    }
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tracing::info!(user_id = %ctx.user_id, "invite identity relinked to its Firebase account");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Test-only router for the organization profile and role-selection
/// endpoints, driven under StubAuth by the integration tests.
#[doc(hidden)]
pub fn organization_router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route("/v1/me/organization", routing::get(my_organization_t))
        .route("/v1/me/select-role", routing::post(select_role_t))
        .route("/v1/me/courses", routing::get(my_courses_t))
        .route(
            "/v1/me/preferences",
            routing::get(my_preferences_t).patch(patch_my_preferences_t),
        )
        .with_state(OrganizationTestState { pool })
}

async fn my_preferences_t(
    State(state): State<OrganizationTestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    my_preferences_inner(&state.pool, ctx.user_id).await
}

async fn patch_my_preferences_t(
    State(state): State<OrganizationTestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(patch): Json<PreferencesPatch>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    patch_my_preferences_inner(&state.pool, ctx.user_id, patch).await
}

async fn my_courses_t(
    State(state): State<OrganizationTestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<MyCourse>>, ApiError> {
    my_courses_inner(&state.pool, &ctx).await
}

async fn my_organization_t(
    State(state): State<OrganizationTestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyOrganizationDto>, ApiError> {
    my_organization_inner(&state.pool, &ctx).await
}

async fn select_role_t(
    State(state): State<OrganizationTestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SelectRoleBody>,
) -> Result<Response, ApiError> {
    select_role_inner(&state.pool, &ctx, body).await
}

async fn my_organization_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<MyOrganizationDto>, ApiError> {
    let tenant_id = ctx.tenant_id.ok_or(ApiError::NotFound)?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<(Uuid, String, String, String, String, String, Option<String>)> =
        sqlx::query_as(
            "SELECT t.id, t.name, t.slug, t.status, t.organization_type,
                    tm.role, tm.enrollment_number
               FROM tenants t
               JOIN tenant_memberships tm
                 ON tm.tenant_id = t.id
                AND tm.user_id = $2
                AND tm.status = 'active'
              WHERE t.id = $1",
        )
        .bind(tenant_id)
        .bind(ctx.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (tenant_id, name, slug, status, organization_type, role, enrollment_number) =
        row.ok_or(ApiError::NotFound)?;
    Ok(Json(MyOrganizationDto {
        tenant_id,
        name,
        slug,
        status,
        organization_type,
        role,
        enrollment_number,
    }))
}

async fn select_role_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    body: SelectRoleBody,
) -> Result<Response, ApiError> {
    let portal = PortalRole::parse(body.role.trim())
        .ok_or_else(|| ApiError::BadRequest("invalid_portal_role".into()))?;

    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Active memberships the caller may actually enter (billing gate applied).
    let workspaces: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT tenant_id, name, role FROM list_my_workspaces()")
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut matching = workspaces
        .iter()
        .filter(|(_, _, role)| portal.matches_tenant_role(role));
    let chosen = matching
        .clone()
        .find(|(tenant_id, _, _)| Some(*tenant_id) == ctx.tenant_id)
        .or_else(|| matching.next());

    match chosen {
        Some((tenant_id, tenant_name, role)) => Ok(Json(SelectedRoleDto {
            tenant_id: *tenant_id,
            tenant_name: tenant_name.clone(),
            role: role.clone(),
        })
        .into_response()),
        None => {
            let mut actual_roles: Vec<String> =
                workspaces.into_iter().map(|(_, _, role)| role).collect();
            actual_roles.sort();
            actual_roles.dedup();
            Ok((
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "error": "role_mismatch",
                    "actual_roles": actual_roles,
                })),
            )
                .into_response())
        }
    }
}

#[derive(Serialize)]
pub struct MeResponse {
    pub user_id: uuid::Uuid,
    pub firebase_uid: String,
    pub email: String,
    pub display_name: Option<String>,
    pub tenant_id: Option<uuid::Uuid>,
    pub tenant_role: Option<core_types::TenantRole>,
    pub is_platform_admin: bool,
}

pub async fn me(Extension(ctx): Extension<RequestContext>) -> Result<Json<MeResponse>, ApiError> {
    Ok(Json(MeResponse {
        user_id: ctx.user_id,
        firebase_uid: ctx.firebase_uid,
        email: ctx.email,
        display_name: ctx.display_name,
        tenant_id: ctx.tenant_id,
        tenant_role: ctx.tenant_role,
        is_platform_admin: ctx.is_platform_admin,
    }))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MyWorkspace {
    pub tenant_id: Uuid,
    pub name: String,
    pub slug: String,
    pub role: String,
    pub current: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MyWorkspacesResponse {
    pub current_tenant_id: Option<Uuid>,
    pub workspaces: Vec<MyWorkspace>,
}

/// Returns only ACTIVE tenant memberships for the signed-in user. The narrow
/// DB function can read tenant display names across those memberships without
/// granting a platform admin implicit tenant access.
pub async fn my_workspaces(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyWorkspacesResponse>, ApiError> {
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(Uuid, String, String, String)> =
        sqlx::query_as("SELECT tenant_id, name, slug, role FROM list_my_workspaces()")
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(MyWorkspacesResponse {
        current_tenant_id: ctx.tenant_id,
        workspaces: rows
            .into_iter()
            .map(|(tenant_id, name, slug, role)| MyWorkspace {
                tenant_id,
                name,
                slug,
                role,
                current: Some(tenant_id) == ctx.tenant_id,
            })
            .collect(),
    }))
}

#[derive(Serialize)]
pub struct MyCourse {
    pub course_id: Uuid,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub role: String,
    pub next_session_at: Option<chrono::DateTime<chrono::Utc>>,
    pub subject_name: Option<String>,
    /// Display names of the course's active assigned teachers.
    pub teacher_names: Vec<String>,
    /// Regular class time "HH:MM" (24h); None when the course has none.
    pub class_start_time: Option<String>,
    pub class_end_time: Option<String>,
}

pub async fn my_courses(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<MyCourse>>, ApiError> {
    my_courses_inner(&state.pool, &ctx).await
}

pub(crate) async fn my_courses_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<Vec<MyCourse>>, ApiError> {
    // Wrap reads in a tx with RLS GUCs so this works under the
    // non-superuser `aulalite_app` role (see migration 20260517000020).
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        Uuid,
        String,
        String,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<String>,
        Vec<String>,
        Option<chrono::NaiveTime>,
        Option<chrono::NaiveTime>,
    )> = sqlx::query_as(
        r#"
            SELECT
                c.id, c.slug, c.title, c.status,
                cm.role,
                (SELECT MIN(starts_at) FROM live_sessions
                  WHERE course_id = c.id
                    AND starts_at >= now()
                    AND status IN ('scheduled','live')) AS next_session_at,
                s.name AS subject_name,
                ARRAY(
                    SELECT COALESCE(NULLIF(btrim(u.display_name), ''), u.email::text)
                      FROM course_memberships t
                      JOIN users u ON u.id = t.user_id
                     WHERE t.course_id = c.id
                       AND t.role = 'teacher'
                       AND t.status = 'active'
                     ORDER BY 1
                ) AS teacher_names,
                c.class_start_time, c.class_end_time
              FROM course_memberships cm
              JOIN courses c ON c.id = cm.course_id
              LEFT JOIN subjects s ON s.id = c.subject_id AND s.tenant_id = c.tenant_id
             WHERE cm.user_id = $1 AND cm.status = 'active'
             ORDER BY c.class_start_time NULLS LAST, c.title
            "#,
    )
    .bind(ctx.user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(
                    course_id,
                    slug,
                    title,
                    status,
                    role,
                    next_session_at,
                    subject_name,
                    teacher_names,
                    class_start_time,
                    class_end_time,
                )| MyCourse {
                    course_id,
                    slug,
                    title,
                    status,
                    role,
                    next_session_at,
                    subject_name,
                    teacher_names,
                    class_start_time: class_start_time
                        .map(crate::handlers::courses::format_class_time),
                    class_end_time: class_end_time.map(crate::handlers::courses::format_class_time),
                },
            )
            .collect(),
    ))
}

#[derive(Serialize)]
pub struct MyActiveSession {
    pub session_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub transport_mode: String,
}

#[derive(Serialize)]
pub struct MyActiveSessionResponse {
    pub active: Option<MyActiveSession>,
}

/// Returns the caller's currently-live session in the active tenant, if
/// any. Lets the UI surface a "you already have a live session in X"
/// banner before the user hits the Start button a second time. Paired
/// with the `live_sessions_one_live_per_user` DB partial unique index
/// for atomic enforcement.
pub async fn my_active_session(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyActiveSessionResponse>, ApiError> {
    let row =
        db::live_sessions::find_live_for_user_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(MyActiveSessionResponse {
        active: row.map(|r| MyActiveSession {
            session_id: r.id,
            course_id: r.course_id,
            title: r.title,
            starts_at: r.actual_started_at.unwrap_or(r.starts_at),
            transport_mode: r.transport_mode,
        }),
    }))
}

#[derive(Deserialize)]
pub struct ScheduleQuery {
    pub days: Option<i64>,
}
#[derive(Serialize)]
pub struct ScheduleEntry {
    pub session_id: Uuid,
    pub course_id: Uuid,
    pub course_title: String,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub status: String,
}

fn normalize_schedule_days(days: Option<i64>) -> Result<i32, ApiError> {
    let days = days.unwrap_or(30);
    if !(1..=180).contains(&days) {
        return Err(ApiError::BadRequest(
            "days must be between 1 and 180".into(),
        ));
    }
    Ok(days as i32)
}

pub async fn my_schedule(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ScheduleQuery>,
) -> Result<Json<Vec<ScheduleEntry>>, ApiError> {
    let days = normalize_schedule_days(q.days)?;
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(
        Uuid,
        Uuid,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
        i32,
        String,
    )> = sqlx::query_as(
        r#"
            SELECT ls.id, ls.course_id, c.title, ls.title, ls.starts_at,
                   ls.duration_minutes, ls.status
              FROM live_sessions ls
              JOIN course_memberships cm
                ON cm.course_id = ls.course_id
               AND cm.user_id = $1
               AND cm.status = 'active'
              JOIN courses c ON c.id = ls.course_id
             WHERE (ls.starts_at + make_interval(mins => ls.duration_minutes)) >= now()
               AND ls.starts_at <= now() + ($2::int || ' days')::interval
               AND ls.status IN ('scheduled','live')
             ORDER BY ls.starts_at
            "#,
    )
    .bind(ctx.user_id)
    .bind(days)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(session_id, course_id, course_title, title, starts_at, dur, status)| {
                    ScheduleEntry {
                        session_id,
                        course_id,
                        course_title,
                        title,
                        starts_at,
                        duration_minutes: dur,
                        status,
                    }
                },
            )
            .collect(),
    ))
}

// ---------------------------------------------------------------------------
// GET /v1/me/transcript — consolidated cross-course academic record
// ---------------------------------------------------------------------------

/// One course's line on the transcript.
#[derive(Serialize)]
pub struct TranscriptCourseDto {
    pub course_id: Uuid,
    pub slug: String,
    pub title: String,
    /// Course lifecycle status (`active`/`archived`/…).
    pub status: String,
    pub role: String,
    /// `active` or `removed` (withdrawn — record retained, flagged in UI).
    pub membership_status: String,
    pub joined_at: chrono::DateTime<chrono::Utc>,
    pub lessons_total: i64,
    pub lessons_completed: i64,
    /// Released, numerically-graded assignment count.
    pub graded_released_count: i64,
    /// Weighted course total as 0..=100 using the SAME math as the staff
    /// gradebook. `None` when there is no counted coursework yet.
    pub weighted_total: Option<f64>,
    /// Letter grade derived from `weighted_total` on the standard A–F scale.
    /// `None` when no weighted total exists.
    pub letter_grade: Option<String>,
    /// Present when a certificate was issued (or revoked) for this course.
    pub certificate: Option<TranscriptCertificateDto>,
}

#[derive(Serialize)]
pub struct TranscriptCertificateDto {
    pub credential_id: String,
    pub status: String,
}

#[derive(Serialize)]
pub struct TranscriptDto {
    pub student_user_id: Uuid,
    pub generated_at: chrono::DateTime<chrono::Utc>,
    pub courses: Vec<TranscriptCourseDto>,
}

/// Map a weighted percentage to a letter grade on the standard college scale:
/// A ≥ 90, B ≥ 80, C ≥ 70, D ≥ 60, else F. Pure + unit-tested; the transcript
/// and any future report-card export must agree on this mapping.
fn letter_for_percent(pct: f64) -> &'static str {
    match pct {
        p if p >= 90.0 => "A",
        p if p >= 80.0 => "B",
        p if p >= 70.0 => "C",
        p if p >= 60.0 => "D",
        _ => "F",
    }
}

fn transcript_bd_f64(v: &sqlx::types::BigDecimal) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0)
}

pub async fn my_transcript(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<TranscriptDto>, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let courses = db::transcripts::courses_for_user(&mut tx, tenant, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let grade_items = db::transcripts::grade_items_for_user(&mut tx, tenant, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let category_rows = db::transcripts::category_weights_for_user(&mut tx, tenant, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Group the flat rows per course for the weighting pass.
    use std::collections::HashMap;
    let mut items_by_course: HashMap<Uuid, Vec<crate::handlers::gradebook::ScoredItem>> =
        HashMap::new();
    let mut graded_count_by_course: HashMap<Uuid, i64> = HashMap::new();
    for it in &grade_items {
        *graded_count_by_course.entry(it.course_id).or_insert(0) += 1;
        items_by_course.entry(it.course_id).or_default().push(
            crate::handlers::gradebook::ScoredItem {
                earned: transcript_bd_f64(&it.numeric_grade),
                max_points: it.max_points.unwrap_or(0) as f64,
                category: it.category_id,
            },
        );
    }
    let mut weights_by_course: HashMap<Uuid, Vec<(Uuid, i32)>> = HashMap::new();
    for c in &category_rows {
        weights_by_course
            .entry(c.course_id)
            .or_default()
            .push((c.category_id, c.weight_percent));
    }

    let out_courses = courses
        .into_iter()
        .map(|c| {
            let items = items_by_course.get(&c.course_id);
            let weights = weights_by_course
                .get(&c.course_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let weighted_total = items.and_then(|items| {
                crate::handlers::gradebook::compute_weighted_total(items, weights)
            });
            TranscriptCourseDto {
                course_id: c.course_id,
                slug: c.slug,
                title: c.title,
                status: c.status,
                role: c.role,
                membership_status: c.membership_status,
                joined_at: c.joined_at,
                lessons_total: c.lessons_total,
                lessons_completed: c.lessons_completed,
                graded_released_count: graded_count_by_course
                    .get(&c.course_id)
                    .copied()
                    .unwrap_or(0),
                weighted_total,
                letter_grade: weighted_total.map(|p| letter_for_percent(p).to_string()),
                certificate: c
                    .credential_id
                    .map(|credential_id| TranscriptCertificateDto {
                        credential_id,
                        status: c.certificate_status.unwrap_or_else(|| "issued".into()),
                    }),
            }
        })
        .collect();

    Ok(Json(TranscriptDto {
        student_user_id: ctx.user_id,
        generated_at: chrono::Utc::now(),
        courses: out_courses,
    }))
}

#[derive(Serialize, Deserialize)]
pub struct PreferencesResponse {
    pub theme: String,
    pub density: String,
    pub tour_dismissed: bool,
    /// The name the user asked to be called by on the dashboards; `None` until
    /// they have been asked (the dashboard then asks once).
    pub first_name: Option<String>,
}

#[derive(Deserialize)]
pub struct PreferencesPatch {
    pub theme: Option<String>,
    pub density: Option<String>,
    pub tour_dismissed: Option<bool>,
    /// Saved as its first word ("Shivam Singh" -> "Shivam").
    #[serde(default)]
    pub first_name: Option<String>,
}

/// Longest first name accepted, in characters.
const MAX_FIRST_NAME_CHARS: usize = 40;

/// The first name shown on the dashboards: the first word of what the user
/// typed ("Shivam Singh" -> "Shivam"). Rejects blank input, anything that
/// looks like an email address, control characters and overlong names.
fn normalize_first_name(raw: &str) -> Result<String, ApiError> {
    let first = raw.split_whitespace().next().unwrap_or("");
    if first.is_empty() {
        return Err(ApiError::BadRequest("first name is required".into()));
    }
    if first.contains('@') {
        return Err(ApiError::BadRequest(
            "enter your name, not your email address".into(),
        ));
    }
    if first.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "first name contains invalid characters".into(),
        ));
    }
    if first.chars().count() > MAX_FIRST_NAME_CHARS {
        return Err(ApiError::BadRequest(format!(
            "first name must be at most {MAX_FIRST_NAME_CHARS} characters"
        )));
    }
    Ok(first.to_string())
}

const THEMES: [&str; 3] = ["system", "light", "dark"];
const DENSITIES: [&str; 3] = ["compact", "comfortable", "spacious"];

fn validate_preference(
    value: &Option<String>,
    allowed: &[&str],
    field: &str,
) -> Result<(), ApiError> {
    match value {
        Some(v) if !allowed.contains(&v.as_str()) => Err(ApiError::BadRequest(format!(
            "invalid {field} preference `{v}`; expected one of {allowed:?}"
        ))),
        _ => Ok(()),
    }
}

pub async fn my_preferences(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    my_preferences_inner(&state.pool, ctx.user_id).await
}

async fn my_preferences_inner(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Json<PreferencesResponse>, ApiError> {
    let (theme, density, tour_dismissed, first_name): (String, String, bool, Option<String>) =
        sqlx::query_as(
            "SELECT theme_preference, density_preference, tour_dismissed, first_name \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(PreferencesResponse {
        theme,
        density,
        tour_dismissed,
        first_name,
    }))
}

pub async fn patch_my_preferences(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(patch): Json<PreferencesPatch>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    patch_my_preferences_inner(&state.pool, ctx.user_id, patch).await
}

async fn patch_my_preferences_inner(
    pool: &PgPool,
    user_id: Uuid,
    patch: PreferencesPatch,
) -> Result<Json<PreferencesResponse>, ApiError> {
    validate_preference(&patch.theme, &THEMES, "theme")?;
    validate_preference(&patch.density, &DENSITIES, "density")?;
    let first_name = patch
        .first_name
        .as_deref()
        .map(normalize_first_name)
        .transpose()?;
    let (theme, density, tour_dismissed, first_name): (String, String, bool, Option<String>) =
        sqlx::query_as(
            "UPDATE users SET theme_preference = COALESCE($2, theme_preference), \
             density_preference = COALESCE($3, density_preference), \
             tour_dismissed = COALESCE($4, tour_dismissed), \
             first_name = COALESCE($5, first_name) \
             WHERE id = $1 \
             RETURNING theme_preference, density_preference, tour_dismissed, first_name",
        )
        .bind(user_id)
        .bind(patch.theme)
        .bind(patch.density)
        .bind(patch.tour_dismissed)
        .bind(first_name)
        .fetch_one(pool)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(PreferencesResponse {
        theme,
        density,
        tour_dismissed,
        first_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        letter_for_percent, normalize_first_name, normalize_schedule_days, validate_preference,
        DENSITIES, THEMES,
    };

    #[test]
    fn transcript_letter_scale_matches_standard_cutoffs() {
        assert_eq!(letter_for_percent(100.0), "A");
        assert_eq!(letter_for_percent(90.0), "A");
        assert_eq!(letter_for_percent(89.999), "B");
        assert_eq!(letter_for_percent(80.0), "B");
        assert_eq!(letter_for_percent(79.5), "C");
        assert_eq!(letter_for_percent(70.0), "C");
        assert_eq!(letter_for_percent(65.0), "D");
        assert_eq!(letter_for_percent(60.0), "D");
        assert_eq!(letter_for_percent(59.9), "F");
        assert_eq!(letter_for_percent(0.0), "F");
    }

    #[test]
    fn preference_validation_accepts_known_values_and_none() {
        for theme in ["system", "light", "dark"] {
            assert!(validate_preference(&Some(theme.into()), &THEMES, "theme").is_ok());
        }
        for density in ["compact", "comfortable", "spacious"] {
            assert!(validate_preference(&Some(density.into()), &DENSITIES, "density").is_ok());
        }
        assert!(validate_preference(&None, &THEMES, "theme").is_ok());
    }

    #[test]
    fn preference_validation_rejects_unknown_values() {
        assert!(validate_preference(&Some("midnight".into()), &THEMES, "theme").is_err());
        assert!(validate_preference(&Some("dense".into()), &DENSITIES, "density").is_err());
    }

    #[test]
    fn first_name_keeps_only_the_first_word() {
        assert_eq!(normalize_first_name("Shivam Singh").unwrap(), "Shivam");
        assert_eq!(
            normalize_first_name("  shivam \t singh  ").unwrap(),
            "shivam"
        );
        assert_eq!(normalize_first_name("Zoë").unwrap(), "Zoë");
        assert_eq!(
            normalize_first_name("Anne-Marie O'Neil").unwrap(),
            "Anne-Marie"
        );
    }

    #[test]
    fn first_name_rejects_blank_email_control_and_overlong_input() {
        assert!(normalize_first_name("").is_err());
        assert!(normalize_first_name("   ").is_err());
        assert!(normalize_first_name("shivam@example.com").is_err());
        assert!(normalize_first_name("bell\u{7}").is_err());
        assert!(normalize_first_name(&"x".repeat(41)).is_err());
        assert!(normalize_first_name(&"x".repeat(40)).is_ok());
    }

    #[test]
    fn schedule_days_defaults_to_thirty() {
        assert_eq!(normalize_schedule_days(None).unwrap(), 30);
    }

    #[test]
    fn schedule_days_accepts_bounds() {
        assert_eq!(normalize_schedule_days(Some(1)).unwrap(), 1);
        assert_eq!(normalize_schedule_days(Some(180)).unwrap(), 180);
    }

    #[test]
    fn schedule_days_rejects_zero_negative_and_large_values() {
        assert!(normalize_schedule_days(Some(0)).is_err());
        assert!(normalize_schedule_days(Some(-1)).is_err());
        assert!(normalize_schedule_days(Some(181)).is_err());
    }
}
