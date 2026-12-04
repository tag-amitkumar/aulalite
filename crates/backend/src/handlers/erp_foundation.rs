// crates/backend/src/handlers/erp_foundation.rs
//! Phase 1 ERP foundation: campuses, academic years, terms, programs, batches
//! (sections) and batch enrollments.
//!
//! Auth shape mirrors `handlers::courses`: every handler extracts
//! `Extension<RequestContext>` (built by the auth middleware) and scopes all
//! reads/writes to `ctx.tenant_id` under RLS. Reads require staff visibility
//! (`OrganizationManage` / `MembersManage` / `Teach`); structural writes
//! require `OrganizationManage`; enrollment writes additionally admit
//! `MembersManage`.
//!
//! NOTE: there is no `crate::auth::middleware::AuthContext` type — the actual
//! extractor pattern in `courses.rs` is `Extension<RequestContext>`; this file
//! follows that.

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::slugger;
use crate::AppState;

// ---------------------------------------------------------------------------
// Pagination + validation helpers
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct Pagination {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn page(q: &Pagination) -> (i64, i64) {
    (
        q.limit.unwrap_or(50).clamp(1, 100),
        q.offset.unwrap_or(0).max(0),
    )
}

fn req_name(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(trimmed.to_string())
}

/// Codes are stored as slugs (`xii-a`, `main-campus`) so they stay URL-safe
/// and unique per tenant.
fn req_code(value: &str) -> Result<String, ApiError> {
    let slug = slugger::slugify(value.trim());
    if slug.is_empty() {
        return Err(ApiError::Validation("code_invalid".into()));
    }
    if slug.len() > 64 {
        return Err(ApiError::Validation("code_too_long".into()));
    }
    Ok(slug)
}

fn req_dates(starts_on: chrono::NaiveDate, ends_on: chrono::NaiveDate) -> Result<(), ApiError> {
    if starts_on >= ends_on {
        return Err(ApiError::Validation(
            "ends_on_must_be_after_starts_on".into(),
        ));
    }
    Ok(())
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

/// Map Postgres integrity errors to stable API errors: unique violations become
/// 409 `already_exists`, foreign-key violations become 422
/// `reference_not_found` (or `still_referenced` on DELETE).
fn integrity_err(e: sqlx::Error, on_delete: bool) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict("already_exists".into()),
            Some("23503") if on_delete => {
                return ApiError::Conflict("still_referenced".into());
            }
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

// ---------------------------------------------------------------------------
// Auth guards (capabilities via core-types through RequestContext)
// ---------------------------------------------------------------------------

fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Staff visibility: org management, member management, or teaching.
fn require_staff_read(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Structural writes: campuses, years, terms, programs, batches.
fn require_org_manage(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Enrollment writes: member managers (admissions office) as well as org admins.
fn require_enrollment_write(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

// ---------------------------------------------------------------------------
// DTOs (local to this file)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CampusDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub code: String,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub principal: Option<String>,
    pub is_main: bool,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AcademicYearDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub starts_on: chrono::NaiveDate,
    pub ends_on: chrono::NaiveDate,
    pub is_current: bool,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TermDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub academic_year_id: Uuid,
    pub name: String,
    pub starts_on: chrono::NaiveDate,
    pub ends_on: chrono::NaiveDate,
    pub is_current: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ProgramDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub campus_id: Option<Uuid>,
    pub name: String,
    pub code: String,
    pub level: String,
    pub duration_months: i32,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BatchDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub campus_id: Uuid,
    pub name: String,
    pub room: Option<String>,
    pub capacity: i32,
    pub class_teacher_id: Option<Uuid>,
    pub active: bool,
    pub enrollment_count: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BatchEnrollmentDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub batch_id: Uuid,
    pub user_id: Uuid,
    pub role: String,
    pub enrolled_on: chrono::NaiveDate,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct CreateCampus {
    pub name: String,
    pub code: String,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub principal: Option<String>,
    #[serde(default)]
    pub is_main: bool,
}

#[derive(Deserialize, Default)]
pub struct PatchCampus {
    pub name: Option<String>,
    pub code: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub address: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub phone: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub principal: Option<Option<String>>,
    pub is_main: Option<bool>,
    pub active: Option<bool>,
}

#[derive(Deserialize)]
pub struct CreateAcademicYear {
    pub name: String,
    pub starts_on: chrono::NaiveDate,
    pub ends_on: chrono::NaiveDate,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchAcademicYear {
    pub name: Option<String>,
    pub starts_on: Option<chrono::NaiveDate>,
    pub ends_on: Option<chrono::NaiveDate>,
    pub is_current: Option<bool>,
    pub status: Option<String>,
}

#[derive(Deserialize)]
pub struct SetCurrentYear {
    pub id: Uuid,
}

#[derive(Deserialize)]
pub struct CreateTerm {
    pub academic_year_id: Uuid,
    pub name: String,
    pub starts_on: chrono::NaiveDate,
    pub ends_on: chrono::NaiveDate,
    #[serde(default)]
    pub is_current: bool,
}

#[derive(Deserialize, Default)]
pub struct PatchTerm {
    pub name: Option<String>,
    pub starts_on: Option<chrono::NaiveDate>,
    pub ends_on: Option<chrono::NaiveDate>,
    pub is_current: Option<bool>,
}

const PROGRAM_LEVELS: &[&str] = &[
    "pre-primary",
    "primary",
    "secondary",
    "sr-secondary",
    "ug",
    "pg",
    "diploma",
];

fn req_level(value: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if PROGRAM_LEVELS.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!(
            "invalid level '{v}' (expected one of {})",
            PROGRAM_LEVELS.join("/")
        )))
    }
}

#[derive(Deserialize)]
pub struct CreateProgram {
    pub name: String,
    pub code: String,
    pub level: String,
    pub duration_months: i32,
    pub campus_id: Option<Uuid>,
}

#[derive(Deserialize, Default)]
pub struct PatchProgram {
    pub name: Option<String>,
    pub code: Option<String>,
    pub level: Option<String>,
    pub duration_months: Option<i32>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub campus_id: Option<Option<Uuid>>,
    pub active: Option<bool>,
}

#[derive(Deserialize)]
pub struct CreateBatch {
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub campus_id: Uuid,
    pub name: String,
    pub room: Option<String>,
    #[serde(default = "default_capacity")]
    pub capacity: i32,
    pub class_teacher_id: Option<Uuid>,
}

fn default_capacity() -> i32 {
    60
}

#[derive(Deserialize, Default)]
pub struct PatchBatch {
    pub name: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub room: Option<Option<String>>,
    pub capacity: Option<i32>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub class_teacher_id: Option<Option<Uuid>>,
    pub active: Option<bool>,
}

const ENROLLMENT_ROLES: &[&str] = &["student", "teacher", "ta"];

#[derive(Deserialize)]
pub struct EnrollBody {
    pub user_id: Uuid,
    #[serde(default = "default_enroll_role")]
    pub role: String,
}

fn default_enroll_role() -> String {
    "student".to_string()
}

#[derive(Deserialize)]
pub struct TransferBody {
    pub user_id: Uuid,
    pub to_batch_id: Uuid,
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/campuses",
            routing::post(create_campus).get(list_campuses),
        )
        .route(
            "/v1/campuses/{id}",
            routing::get(get_campus)
                .patch(patch_campus)
                .delete(delete_campus),
        )
        .route("/v1/academic-years/current", routing::put(set_current_year))
        .route(
            "/v1/academic-years",
            routing::post(create_year).get(list_years),
        )
        .route(
            "/v1/academic-years/{id}",
            routing::get(get_year).patch(patch_year).delete(delete_year),
        )
        .route(
            "/v1/academic-years/{id}/terms",
            routing::get(list_terms_for_year),
        )
        .route("/v1/terms", routing::post(create_term).get(list_terms))
        .route(
            "/v1/terms/{id}",
            routing::get(get_term).patch(patch_term).delete(delete_term),
        )
        .route(
            "/v1/programs",
            routing::post(create_program).get(list_programs),
        )
        .route(
            "/v1/programs/{id}",
            routing::get(get_program)
                .patch(patch_program)
                .delete(delete_program),
        )
        .route("/v1/batches", routing::post(create_batch).get(list_batches))
        .route(
            "/v1/batches/{id}",
            routing::get(get_batch)
                .patch(patch_batch)
                .delete(delete_batch),
        )
        .route("/v1/batches/{id}/enroll", routing::post(enroll))
        .route("/v1/batches/{id}/transfer", routing::post(transfer))
}

// ---------------------------------------------------------------------------
// Shared DB helpers (RLS-scoped: callers must already hold a context tx)
// ---------------------------------------------------------------------------

async fn active_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<bool, ApiError> {
    let exists: Option<bool> = sqlx::query_scalar(
        "SELECT true FROM tenant_memberships
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(exists.unwrap_or(false))
}

async fn clear_current_year(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE academic_years SET is_current = false, updated_at = now()
          WHERE tenant_id = $1 AND is_current = true",
    )
    .bind(tenant_id)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

async fn fetch_year(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<AcademicYearDto>, ApiError> {
    sqlx::query_as::<_, AcademicYearDto>(
        "SELECT id, tenant_id, name, starts_on, ends_on, is_current, status,
                created_at, updated_at
           FROM academic_years WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

const BATCH_COLS: &str = "b.id, b.tenant_id, b.program_id, b.academic_year_id, b.campus_id,
    b.name, b.room, b.capacity, b.class_teacher_id, b.active,
    (SELECT COUNT(*) FROM batch_enrollments e
      WHERE e.batch_id = b.id AND e.status = 'active') AS enrollment_count,
    b.created_at, b.updated_at";

async fn fetch_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<BatchDto>, ApiError> {
    sqlx::query_as::<_, BatchDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLS} FROM batches b WHERE b.id = $1 AND b.tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn fetch_batch_locked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<BatchDto>, ApiError> {
    // P0 race fix: lock the batch row BEFORE the capacity check and hold the
    // lock to commit, so concurrent enroll/transfer txns serialize on the
    // batch instead of both seeing a stale COUNT(*) and overfilling.
    // Lock ordering (shared with erp_admissions): batch FOR UPDATE first,
    // then tenant seat lock. Foundation enroll/transfer hold only batch
    // lock(s); admissions convert/create/patch take the batch lock via
    // `batch_has_space_locked` before `check_seat_available` (tenant lock).
    sqlx::query_as::<_, BatchDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLS} FROM batches b WHERE b.id = $1 AND b.tenant_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn active_enrollment_count(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    batch_id: Uuid,
) -> Result<i64, ApiError> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM batch_enrollments WHERE tenant_id = $1 AND batch_id = $2 AND status = 'active'",
    )
    .bind(tenant_id)
    .bind(batch_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)
}

/// Keep the SIS record in step with the batch roster.
///
/// `student_profiles.batch_id` is what billing (`erp_finance::generate_invoices`)
/// and the student list read, while capacity is counted from
/// `batch_enrollments`; enrolling or transferring a student without this write
/// leaves the two views disagreeing. `student_profiles` is
/// `UNIQUE (tenant_id, user_id)`, so this updates at most one row and is a
/// no-op for users with no SIS record.
async fn sync_student_profile_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
    batch_id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE student_profiles SET batch_id = $1, updated_at = now()
          WHERE tenant_id = $2 AND user_id = $3",
    )
    .bind(batch_id)
    .bind(tenant_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Campuses
// ---------------------------------------------------------------------------

async fn create_campus(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateCampus>,
) -> Result<Json<CampusDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_name(&body.name, "name", 200)?;
    let code = req_code(&body.code)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, CampusDto>(
        "INSERT INTO campuses (tenant_id, name, code, address, phone, principal, is_main)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, tenant_id, name, code, address, phone, principal,
                   is_main, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(&name)
    .bind(&code)
    .bind(
        body.address
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(
        body.phone
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(
        body.principal
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(body.is_main)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_campuses(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<CampusDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, CampusDto>(
        "SELECT id, tenant_id, name, code, address, phone, principal,
                is_main, active, created_at, updated_at
           FROM campuses WHERE tenant_id = $1
          ORDER BY is_main DESC, name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_campus(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CampusDto>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, CampusDto>(
        "SELECT id, tenant_id, name, code, address, phone, principal,
                is_main, active, created_at, updated_at
           FROM campuses WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_campus(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchCampus>,
) -> Result<Json<CampusDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let name = body
        .name
        .as_deref()
        .map(|v| req_name(v, "name", 200))
        .transpose()?;
    let code = body.code.as_deref().map(req_code).transpose()?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = sqlx::query_as::<_, CampusDto>(
        "SELECT id, tenant_id, name, code, address, phone, principal,
                is_main, active, created_at, updated_at
           FROM campuses WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;

    let row = sqlx::query_as::<_, CampusDto>(
        "UPDATE campuses SET name = $1, code = $2, address = $3, phone = $4,
                principal = $5, is_main = $6, active = $7, updated_at = now()
          WHERE id = $8 AND tenant_id = $9
         RETURNING id, tenant_id, name, code, address, phone, principal,
                   is_main, active, created_at, updated_at",
    )
    .bind(name.unwrap_or(current.name))
    .bind(code.unwrap_or(current.code))
    .bind(body.address.unwrap_or(current.address))
    .bind(body.phone.unwrap_or(current.phone))
    .bind(body.principal.unwrap_or(current.principal))
    .bind(body.is_main.unwrap_or(current.is_main))
    .bind(body.active.unwrap_or(current.active))
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_campus(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM campuses WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Academic years
// ---------------------------------------------------------------------------

fn req_year_status(value: Option<&str>) -> Result<String, ApiError> {
    match value.map(str::trim) {
        None | Some("") => Ok("upcoming".to_string()),
        Some(s) if matches!(s, "upcoming" | "ongoing" | "completed" | "archived") => {
            Ok(s.to_string())
        }
        Some(s) => Err(ApiError::Validation(format!("invalid status '{s}'"))),
    }
}

async fn create_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateAcademicYear>,
) -> Result<Json<AcademicYearDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_name(&body.name, "name", 64)?;
    req_dates(body.starts_on, body.ends_on)?;
    let status = req_year_status(body.status.as_deref())?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Single current per tenant, flipped transactionally; the partial unique
    // index is the backstop against races.
    if body.is_current {
        clear_current_year(&mut tx, tenant).await?;
    }
    let row = sqlx::query_as::<_, AcademicYearDto>(
        "INSERT INTO academic_years (tenant_id, name, starts_on, ends_on, is_current, status)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, tenant_id, name, starts_on, ends_on, is_current, status,
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(&name)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .bind(body.is_current)
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_years(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<AcademicYearDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, AcademicYearDto>(
        "SELECT id, tenant_id, name, starts_on, ends_on, is_current, status,
                created_at, updated_at
           FROM academic_years WHERE tenant_id = $1
          ORDER BY starts_on DESC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AcademicYearDto>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_year(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchAcademicYear>,
) -> Result<Json<AcademicYearDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_year(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let name = body
        .name
        .as_deref()
        .map(|v| req_name(v, "name", 64))
        .transpose()?
        .unwrap_or(current.name);
    let starts_on = body.starts_on.unwrap_or(current.starts_on);
    let ends_on = body.ends_on.unwrap_or(current.ends_on);
    req_dates(starts_on, ends_on)?;
    // `create_term` / `patch_term` reject any term outside its year, so a year
    // narrowed past an existing term would leave that term un-editable (even a
    // rename re-runs the check). Refuse the narrowing instead.
    if starts_on != current.starts_on || ends_on != current.ends_on {
        let outside = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM terms
              WHERE tenant_id = $1 AND academic_year_id = $2
                AND (starts_on < $3 OR ends_on > $4)",
        )
        .bind(tenant)
        .bind(id)
        .bind(starts_on)
        .bind(ends_on)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if outside > 0 {
            return Err(ApiError::Validation("terms_outside_new_year_range".into()));
        }
    }
    let status = body
        .status
        .as_deref()
        .map(|v| req_year_status(Some(v)))
        .transpose()?
        .unwrap_or(current.status);
    let is_current = body.is_current.unwrap_or(current.is_current);
    if is_current {
        clear_current_year(&mut tx, tenant).await?;
    }
    let row = sqlx::query_as::<_, AcademicYearDto>(
        "UPDATE academic_years SET name = $1, starts_on = $2, ends_on = $3,
                is_current = $4, status = $5, updated_at = now()
          WHERE id = $6 AND tenant_id = $7
         RETURNING id, tenant_id, name, starts_on, ends_on, is_current, status,
                   created_at, updated_at",
    )
    .bind(name)
    .bind(starts_on)
    .bind(ends_on)
    .bind(is_current)
    .bind(status)
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM academic_years WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// PUT /v1/academic-years/current — flip the tenant's current year in one
/// transaction so there is never zero or two current years.
async fn set_current_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SetCurrentYear>,
) -> Result<Json<AcademicYearDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_year(&mut tx, tenant, body.id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    clear_current_year(&mut tx, tenant).await?;
    let row = sqlx::query_as::<_, AcademicYearDto>(
        "UPDATE academic_years SET is_current = true, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING id, tenant_id, name, starts_on, ends_on, is_current, status,
                   created_at, updated_at",
    )
    .bind(body.id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// Terms
// ---------------------------------------------------------------------------

fn check_term_within_year(
    term_starts: chrono::NaiveDate,
    term_ends: chrono::NaiveDate,
    year: &AcademicYearDto,
) -> Result<(), ApiError> {
    if term_starts < year.starts_on || term_ends > year.ends_on {
        return Err(ApiError::Validation("term_outside_academic_year".into()));
    }
    Ok(())
}

async fn create_term(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateTerm>,
) -> Result<Json<TermDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_name(&body.name, "name", 64)?;
    req_dates(body.starts_on, body.ends_on)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let year = fetch_year(&mut tx, tenant, body.academic_year_id)
        .await?
        .ok_or(ApiError::Validation("academic_year_not_found".into()))?;
    check_term_within_year(body.starts_on, body.ends_on, &year)?;

    let row = sqlx::query_as::<_, TermDto>(
        "INSERT INTO terms (tenant_id, academic_year_id, name, starts_on, ends_on, is_current)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, tenant_id, academic_year_id, name, starts_on, ends_on,
                   is_current, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.academic_year_id)
    .bind(&name)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .bind(body.is_current)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_terms(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<TermDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, TermDto>(
        "SELECT id, tenant_id, academic_year_id, name, starts_on, ends_on,
                is_current, created_at, updated_at
           FROM terms WHERE tenant_id = $1
          ORDER BY starts_on ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

/// Nested list: GET /v1/academic-years/{id}/terms.
async fn list_terms_for_year(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<TermDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_year(&mut tx, tenant, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows = sqlx::query_as::<_, TermDto>(
        "SELECT id, tenant_id, academic_year_id, name, starts_on, ends_on,
                is_current, created_at, updated_at
           FROM terms WHERE tenant_id = $1 AND academic_year_id = $2
          ORDER BY starts_on ASC LIMIT $3 OFFSET $4",
    )
    .bind(tenant)
    .bind(id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_term(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<TermDto>, ApiError> {
    sqlx::query_as::<_, TermDto>(
        "SELECT id, tenant_id, academic_year_id, name, starts_on, ends_on,
                is_current, created_at, updated_at
           FROM terms WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn get_term(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<TermDto>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_term(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_term(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchTerm>,
) -> Result<Json<TermDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_term(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let name = body
        .name
        .as_deref()
        .map(|v| req_name(v, "name", 64))
        .transpose()?
        .unwrap_or(current.name);
    let starts_on = body.starts_on.unwrap_or(current.starts_on);
    let ends_on = body.ends_on.unwrap_or(current.ends_on);
    req_dates(starts_on, ends_on)?;
    let year = fetch_year(&mut tx, tenant, current.academic_year_id)
        .await?
        .ok_or(ApiError::Validation("academic_year_not_found".into()))?;
    check_term_within_year(starts_on, ends_on, &year)?;

    let row = sqlx::query_as::<_, TermDto>(
        "UPDATE terms SET name = $1, starts_on = $2, ends_on = $3, is_current = $4,
                updated_at = now()
          WHERE id = $5 AND tenant_id = $6
         RETURNING id, tenant_id, academic_year_id, name, starts_on, ends_on,
                   is_current, created_at, updated_at",
    )
    .bind(name)
    .bind(starts_on)
    .bind(ends_on)
    .bind(body.is_current.unwrap_or(current.is_current))
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_term(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM terms WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Programs
// ---------------------------------------------------------------------------

async fn create_program(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateProgram>,
) -> Result<Json<ProgramDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_name(&body.name, "name", 200)?;
    let code = req_code(&body.code)?;
    let level = req_level(&body.level)?;
    if body.duration_months <= 0 {
        return Err(ApiError::Validation(
            "duration_months_must_be_positive".into(),
        ));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if let Some(campus_id) = body.campus_id {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM campuses WHERE id = $1 AND tenant_id = $2")
                .bind(campus_id)
                .bind(tenant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        if exists.is_none() {
            return Err(ApiError::Validation("campus_not_found".into()));
        }
    }
    let row = sqlx::query_as::<_, ProgramDto>(
        "INSERT INTO programs (tenant_id, campus_id, name, code, level, duration_months)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, tenant_id, campus_id, name, code, level, duration_months,
                   active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.campus_id)
    .bind(&name)
    .bind(&code)
    .bind(&level)
    .bind(body.duration_months)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_programs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<ProgramDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, ProgramDto>(
        "SELECT id, tenant_id, campus_id, name, code, level, duration_months,
                active, created_at, updated_at
           FROM programs WHERE tenant_id = $1
          ORDER BY name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_program(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<ProgramDto>, ApiError> {
    sqlx::query_as::<_, ProgramDto>(
        "SELECT id, tenant_id, campus_id, name, code, level, duration_months,
                active, created_at, updated_at
           FROM programs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn get_program(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ProgramDto>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_program(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_program(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchProgram>,
) -> Result<Json<ProgramDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_program(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let name = body
        .name
        .as_deref()
        .map(|v| req_name(v, "name", 200))
        .transpose()?
        .unwrap_or(current.name);
    let code = body
        .code
        .as_deref()
        .map(req_code)
        .transpose()?
        .unwrap_or(current.code);
    let level = body
        .level
        .as_deref()
        .map(req_level)
        .transpose()?
        .unwrap_or(current.level);
    let duration_months = body.duration_months.unwrap_or(current.duration_months);
    if duration_months <= 0 {
        return Err(ApiError::Validation(
            "duration_months_must_be_positive".into(),
        ));
    }
    let campus_id = body.campus_id.unwrap_or(current.campus_id);
    if let Some(campus_id) = campus_id {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM campuses WHERE id = $1 AND tenant_id = $2")
                .bind(campus_id)
                .bind(tenant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        if exists.is_none() {
            return Err(ApiError::Validation("campus_not_found".into()));
        }
    }

    let row = sqlx::query_as::<_, ProgramDto>(
        "UPDATE programs SET name = $1, code = $2, level = $3, duration_months = $4,
                campus_id = $5, active = $6, updated_at = now()
          WHERE id = $7 AND tenant_id = $8
         RETURNING id, tenant_id, campus_id, name, code, level, duration_months,
                   active, created_at, updated_at",
    )
    .bind(name)
    .bind(code)
    .bind(level)
    .bind(duration_months)
    .bind(campus_id)
    .bind(body.active.unwrap_or(current.active))
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_program(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM programs WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Batches
// ---------------------------------------------------------------------------

async fn assert_batch_parents(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    program_id: Uuid,
    academic_year_id: Uuid,
    campus_id: Uuid,
    class_teacher_id: Option<Uuid>,
) -> Result<(), ApiError> {
    for (table, id) in [
        ("programs", program_id),
        ("academic_years", academic_year_id),
        ("campuses", campus_id),
    ] {
        // Table names are fixed by the match above, never user input.
        let exists: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE id = $1 AND tenant_id = $2"
        )))
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
        if exists.is_none() {
            return Err(ApiError::Validation(format!("{table}_not_found")));
        }
    }
    if let Some(teacher_id) = class_teacher_id {
        if !active_member(tx, tenant_id, teacher_id).await? {
            return Err(ApiError::Validation("class_teacher_not_in_tenant".into()));
        }
    }
    Ok(())
}

async fn create_batch(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateBatch>,
) -> Result<Json<BatchDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_name(&body.name, "name", 64)?;
    if body.capacity <= 0 {
        return Err(ApiError::Validation("capacity_must_be_positive".into()));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    assert_batch_parents(
        &mut tx,
        tenant,
        body.program_id,
        body.academic_year_id,
        body.campus_id,
        body.class_teacher_id,
    )
    .await?;

    let row = sqlx::query_as::<_, BatchDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO batches
            (tenant_id, program_id, academic_year_id, campus_id, name, room,
             capacity, class_teacher_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING {BATCH_COLS}"
    )))
    .bind(tenant)
    .bind(body.program_id)
    .bind(body.academic_year_id)
    .bind(body.campus_id)
    .bind(&name)
    .bind(
        body.room
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(body.capacity)
    .bind(body.class_teacher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_batches(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<BatchDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, BatchDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLS} FROM batches b
          WHERE b.tenant_id = $1 ORDER BY b.name ASC LIMIT $2 OFFSET $3"
    )))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_batch(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<BatchDto>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_batch(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_batch(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchBatch>,
) -> Result<Json<BatchDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_batch(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let name = body
        .name
        .as_deref()
        .map(|v| req_name(v, "name", 64))
        .transpose()?
        .unwrap_or(current.name);
    let capacity = body.capacity.unwrap_or(current.capacity);
    if capacity <= 0 {
        return Err(ApiError::Validation("capacity_must_be_positive".into()));
    }
    let class_teacher_id = body.class_teacher_id.unwrap_or(current.class_teacher_id);
    if let Some(teacher_id) = class_teacher_id {
        if !active_member(&mut tx, tenant, teacher_id).await? {
            return Err(ApiError::Validation("class_teacher_not_in_tenant".into()));
        }
    }
    // Shrinking below the live roster is rejected so students are never
    // silently over capacity; move them out first.
    if i64::from(capacity) < current.enrollment_count {
        return Err(ApiError::Validation(
            "capacity_below_enrollment_count".into(),
        ));
    }

    let row = sqlx::query_as::<_, BatchDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE batches SET name = $1, room = $2, capacity = $3,
                class_teacher_id = $4, active = $5, updated_at = now()
          WHERE id = $6 AND tenant_id = $7
         RETURNING {BATCH_COLS}"
    )))
    .bind(name)
    .bind(body.room.unwrap_or(current.room))
    .bind(capacity)
    .bind(class_teacher_id)
    .bind(body.active.unwrap_or(current.active))
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_batch(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Enrollments cascade (ON DELETE CASCADE); batches referenced elsewhere
    // are RESTRICTed and surface as 409 still_referenced.
    let res = sqlx::query("DELETE FROM batches WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Batch enrollments: enroll + transfer
// ---------------------------------------------------------------------------

fn req_enroll_role(value: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if ENROLLMENT_ROLES.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!("invalid role '{v}'")))
    }
}

/// POST /v1/batches/{id}/enroll — add a tenant member to the batch.
/// Idempotent-ish: re-enrolling an active member is 409; a previously
/// dropped/completed/transferred row is reactivated.
async fn enroll(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<EnrollBody>,
) -> Result<Json<BatchEnrollmentDto>, ApiError> {
    require_enrollment_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let role = req_enroll_role(&body.role)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let batch = fetch_batch_locked(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !active_member(&mut tx, tenant, body.user_id).await? {
        return Err(ApiError::Validation("user_not_in_tenant".into()));
    }

    let existing = sqlx::query_as::<_, BatchEnrollmentDto>(
        "SELECT id, tenant_id, batch_id, user_id, role, enrolled_on, status,
                created_at, updated_at
           FROM batch_enrollments WHERE tenant_id = $1 AND batch_id = $2 AND user_id = $3 FOR UPDATE",
    )
    .bind(tenant)
    .bind(id)
    .bind(body.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;

    if let Some(current) = existing {
        if current.status == "active" {
            return Err(ApiError::Conflict("already_enrolled".into()));
        }
        if active_enrollment_count(&mut tx, tenant, id).await? >= i64::from(batch.capacity) {
            return Err(ApiError::Conflict("batch_full".into()));
        }
        let row = sqlx::query_as::<_, BatchEnrollmentDto>(
            "UPDATE batch_enrollments
                SET status = 'active', role = $1, updated_at = now()
              WHERE tenant_id = $2 AND batch_id = $3 AND user_id = $4
             RETURNING id, tenant_id, batch_id, user_id, role, enrolled_on, status,
                       created_at, updated_at",
        )
        .bind(&role)
        .bind(tenant)
        .bind(id)
        .bind(body.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if role == "student" {
            sync_student_profile_batch(&mut tx, tenant, body.user_id, id).await?;
        }
        tx.commit().await.map_err(internal)?;
        return Ok(Json(row));
    }

    if active_enrollment_count(&mut tx, tenant, id).await? >= i64::from(batch.capacity) {
        return Err(ApiError::Conflict("batch_full".into()));
    }
    let row = sqlx::query_as::<_, BatchEnrollmentDto>(
        "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role)
         VALUES ($1, $2, $3, $4)
         RETURNING id, tenant_id, batch_id, user_id, role, enrolled_on, status,
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(body.user_id)
    .bind(&role)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    if role == "student" {
        sync_student_profile_batch(&mut tx, tenant, body.user_id, id).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

/// POST /v1/batches/{id}/transfer — move an actively-enrolled user to another
/// batch in the same tenant. Transactional: the source row flips to
/// `transferred` and the destination row becomes `active` (inserted, or
/// reactivated on conflict) atomically.
async fn transfer(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<TransferBody>,
) -> Result<Json<BatchEnrollmentDto>, ApiError> {
    require_enrollment_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    if body.to_batch_id == id {
        return Err(ApiError::Validation("cannot_transfer_to_same_batch".into()));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    fetch_batch(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // P0 race fix: lock the destination batch row BEFORE the space check and
    // hold to commit, so concurrent transfers/enrolls serialize on capacity.
    // Lock ordering: batch FOR UPDATE first, then tenant seat lock (see
    // fetch_batch_locked; admissions takes locks in the same order).
    let dest = fetch_batch_locked(&mut tx, tenant, body.to_batch_id)
        .await?
        .ok_or(ApiError::Validation("to_batch_not_found".into()))?;

    let source = sqlx::query_as::<_, BatchEnrollmentDto>(
        "SELECT id, tenant_id, batch_id, user_id, role, enrolled_on, status,
                created_at, updated_at
           FROM batch_enrollments
          WHERE tenant_id = $1 AND batch_id = $2 AND user_id = $3 AND status = 'active' FOR UPDATE",
    )
    .bind(tenant)
    .bind(id)
    .bind(body.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;

    if active_enrollment_count(&mut tx, tenant, body.to_batch_id).await? >= i64::from(dest.capacity)
    {
        return Err(ApiError::Conflict("batch_full".into()));
    }

    sqlx::query(
        "UPDATE batch_enrollments SET status = 'transferred', updated_at = now()
          WHERE tenant_id = $1 AND batch_id = $2 AND user_id = $3 AND status = 'active'",
    )
    .bind(tenant)
    .bind(id)
    .bind(body.user_id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    let row = sqlx::query_as::<_, BatchEnrollmentDto>(
        "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
         VALUES ($1, $2, $3, $4, 'active')
         ON CONFLICT (batch_id, user_id)
         DO UPDATE SET status = 'active', role = EXCLUDED.role, updated_at = now()
         RETURNING id, tenant_id, batch_id, user_id, role, enrolled_on, status,
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.to_batch_id)
    .bind(body.user_id)
    .bind(&source.role)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    if source.role == "student" {
        sync_student_profile_batch(&mut tx, tenant, body.user_id, body.to_batch_id).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}
