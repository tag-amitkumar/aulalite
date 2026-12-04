// crates/backend/src/handlers/erp_hr.rs
//! Phase 4 ERP: HR — staff profiles, leave types, leave applications/decisions,
//! and staff attendance.
//!
//! Routes (all under the authed router; `RequestContext` comes from `Extension`):
//!   * GET    /v1/staff                        — list (teach / members-manage / org-manage)
//!   * POST   /v1/staff                        — create (members-manage / org-manage)
//!   * GET    /v1/staff/{id}                   — read (teach+)
//!   * PATCH  /v1/staff/{id}                   — update (members-manage / org-manage)
//!   * DELETE /v1/staff/{id}                   — delete (members-manage / org-manage)
//!   * GET    /v1/leave-types                  — list (teach+)
//!   * POST   /v1/leave-types                  — create (members-manage / org-manage)
//!   * PATCH  /v1/leave-types/{id}             — update (members-manage / org-manage)
//!   * DELETE /v1/leave-types/{id}             — delete (members-manage / org-manage)
//!   * GET    /v1/leaves                       — list (teach+)
//!   * POST   /v1/leaves                       — apply for self (teach+) /
//!                                               on behalf (members-manage / org-manage)
//!   * POST   /v1/leaves/{id}/decision         — approve/reject/cancel (members-manage / org-manage)
//!   * GET    /v1/staff-attendance             — list (teach+)
//!   * POST   /v1/staff-attendance             — mark/upsert (members-manage / org-manage)
//!   * GET    /v1/staff-attendance/summary     — counts per status + per staff (teach+)
//!
//! Every query runs inside a tx with the RLS GUCs set
//! (`db::begin_with_context` / `db::set_request_guc`), so the
//! `tenant_isolation` policies apply under the `aulalite_app` role.
use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::BigDecimal;
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/staff", routing::get(list_staff).post(create_staff))
        .route(
            "/v1/staff/{id}",
            routing::get(get_staff)
                .patch(patch_staff)
                .delete(delete_staff),
        )
        .route(
            "/v1/leave-types",
            routing::get(list_leave_types).post(create_leave_type),
        )
        .route(
            "/v1/leave-types/{id}",
            routing::patch(patch_leave_type).delete(delete_leave_type),
        )
        .route("/v1/leaves", routing::get(list_leaves).post(apply_leave))
        .route("/v1/leaves/{id}/decision", routing::post(decide_leave))
        .route(
            "/v1/staff-attendance/summary",
            routing::get(attendance_summary),
        )
        .route(
            "/v1/staff-attendance",
            routing::get(list_attendance).post(mark_attendance),
        )
}

// ============================================================================
// Shared helpers
// ============================================================================

fn tenant_of(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

fn can_read_hr(ctx: &RequestContext) -> bool {
    ctx.can_teach() || ctx.can_manage_members() || ctx.can_manage_organization()
}

fn require_read_hr(ctx: &RequestContext) -> Result<(), ApiError> {
    if can_read_hr(ctx) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_hr_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_members() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn clamp_pagination(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = offset.unwrap_or(0).max(0);
    (limit, offset)
}

fn map_unique(err: sqlx::Error, conflict_msg: &str) -> ApiError {
    if let sqlx::Error::Database(dbe) = &err {
        if dbe.is_unique_violation() {
            return ApiError::Conflict(conflict_msg.into());
        }
        if dbe.is_foreign_key_violation() {
            return ApiError::Validation("referenced_not_found".into());
        }
    }
    ApiError::Internal(err.to_string())
}

fn validate_employment_type(v: &str) -> Result<(), ApiError> {
    if matches!(v, "full_time" | "part_time" | "contract" | "visiting") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_employment_type".into()))
    }
}

fn validate_staff_status(v: &str) -> Result<(), ApiError> {
    if matches!(v, "active" | "on_leave" | "exited") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_staff_status".into()))
    }
}

fn salary_to_decimal(v: f64) -> Result<BigDecimal, ApiError> {
    if !v.is_finite() || v < 0.0 {
        return Err(ApiError::Validation("salary_monthly_invalid".into()));
    }
    // NOTE: f64 -> decimal via Display string keeps the stored value faithful to
    // the JSON number the client sent (avoids binary-float artefacts from
    // BigDecimal::from(f64)). API stays f64 in / f64 out; no contract change.
    BigDecimal::from_str(&v.to_string())
        .map_err(|_| ApiError::Validation("salary_monthly_invalid".into()))
}

fn salary_to_f64(v: Option<BigDecimal>) -> Option<f64> {
    v.and_then(|d| d.to_string().parse::<f64>().ok())
}

async fn user_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> Result<bool, ApiError> {
    let found: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(found.is_some())
}

// ============================================================================
// Staff profiles
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct StaffProfileRow {
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    employee_code: String,
    designation: String,
    department: String,
    campus_id: Option<Uuid>,
    joining_date: NaiveDate,
    employment_type: String,
    salary_monthly: Option<BigDecimal>,
    bank: serde_json::Value,
    qualifications: serde_json::Value,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct StaffProfileDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub employee_code: String,
    pub designation: String,
    pub department: String,
    pub campus_id: Option<Uuid>,
    pub joining_date: NaiveDate,
    pub employment_type: String,
    pub salary_monthly: Option<f64>,
    pub bank: serde_json::Value,
    pub qualifications: serde_json::Value,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<StaffProfileRow> for StaffProfileDto {
    fn from(r: StaffProfileRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            user_id: r.user_id,
            employee_code: r.employee_code,
            designation: r.designation,
            department: r.department,
            campus_id: r.campus_id,
            joining_date: r.joining_date,
            employment_type: r.employment_type,
            salary_monthly: salary_to_f64(r.salary_monthly),
            bank: r.bank,
            qualifications: r.qualifications,
            status: r.status,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const STAFF_COLS: &str = "id, tenant_id, user_id, employee_code, designation, department, campus_id, joining_date, employment_type, salary_monthly, bank, qualifications, status, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateStaff {
    pub user_id: Uuid,
    pub employee_code: String,
    pub designation: String,
    pub department: String,
    pub campus_id: Option<Uuid>,
    pub joining_date: Option<NaiveDate>,
    pub employment_type: Option<String>,
    pub salary_monthly: Option<f64>,
    pub bank: Option<serde_json::Value>,
    pub qualifications: Option<serde_json::Value>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchStaff {
    pub employee_code: Option<String>,
    pub designation: Option<String>,
    pub department: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub campus_id: Option<Option<Uuid>>,
    pub joining_date: Option<NaiveDate>,
    pub employment_type: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub salary_monthly: Option<Option<f64>>,
    pub bank: Option<serde_json::Value>,
    pub qualifications: Option<serde_json::Value>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct StaffListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub status: Option<String>,
    pub department: Option<String>,
    pub search: Option<String>,
}

async fn list_staff(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<StaffListQuery>,
) -> Result<Json<Vec<StaffProfileDto>>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(ref st) = q.status {
        validate_staff_status(st)?;
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, StaffProfileRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {STAFF_COLS} FROM staff_profiles
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR status = $2)
            AND ($3::text IS NULL OR department = $3)
            AND ($4::text IS NULL
                 OR employee_code ILIKE '%' || $4 || '%'
                 OR designation ILIKE '%' || $4 || '%')
          ORDER BY created_at DESC, id DESC
          LIMIT $5 OFFSET $6"
    )))
    .bind(tenant)
    .bind(q.status.as_deref())
    .bind(q.department.as_deref())
    .bind(q.search.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn create_staff(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateStaff>,
) -> Result<Json<StaffProfileDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let code = b.employee_code.trim();
    if code.is_empty() {
        return Err(ApiError::Validation("employee_code_required".into()));
    }
    if code.chars().count() > 50 {
        return Err(ApiError::Validation("employee_code_too_long".into()));
    }
    if b.designation.trim().is_empty() {
        return Err(ApiError::Validation("designation_required".into()));
    }
    if b.department.trim().is_empty() {
        return Err(ApiError::Validation("department_required".into()));
    }
    let employment_type = b.employment_type.as_deref().unwrap_or("full_time");
    validate_employment_type(employment_type)?;
    let status = b.status.as_deref().unwrap_or("active");
    validate_staff_status(status)?;
    let salary = b.salary_monthly.map(salary_to_decimal).transpose()?;
    let bank = b.bank.unwrap_or(serde_json::json!({}));
    let qualifications = b.qualifications.unwrap_or(serde_json::json!([]));

    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !user_exists(&mut tx, b.user_id).await? {
        return Err(ApiError::Validation("user_not_found".into()));
    }
    let row = sqlx::query_as::<_, StaffProfileRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO staff_profiles
            (tenant_id, user_id, employee_code, designation, department, campus_id,
             joining_date, employment_type, salary_monthly, bank, qualifications, status)
         VALUES ($1, $2, $3, $4, $5, $6,
                 COALESCE($7, CURRENT_DATE), $8, $9, $10, $11, $12)
         RETURNING {STAFF_COLS}"
    )))
    .bind(tenant)
    .bind(b.user_id)
    .bind(code)
    .bind(b.designation.trim())
    .bind(b.department.trim())
    .bind(b.campus_id)
    .bind(b.joining_date)
    .bind(employment_type)
    .bind(salary)
    .bind(bank)
    .bind(qualifications)
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "employee_code_taken"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn get_staff(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<StaffProfileDto>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, StaffProfileRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {STAFF_COLS} FROM staff_profiles WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    row.map(Into::into).map(Json).ok_or(ApiError::NotFound)
}

async fn patch_staff(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchStaff>,
) -> Result<Json<StaffProfileDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(ref v) = b.employment_type {
        validate_employment_type(v)?;
    }
    if let Some(ref v) = b.status {
        validate_staff_status(v)?;
    }
    if let Some(ref code) = b.employee_code {
        if code.trim().is_empty() {
            return Err(ApiError::Validation("employee_code_required".into()));
        }
    }
    let salary: Option<Option<BigDecimal>> = b
        .salary_monthly
        .map(|opt| opt.map(salary_to_decimal).transpose())
        .transpose()?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, StaffProfileRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE staff_profiles SET
            employee_code = COALESCE($2, employee_code),
            designation = COALESCE($3, designation),
            department = COALESCE($4, department),
            campus_id = COALESCE($5, campus_id),
            joining_date = COALESCE($6, joining_date),
            employment_type = COALESCE($7, employment_type),
            salary_monthly = COALESCE($8, salary_monthly),
            bank = COALESCE($9, bank),
            qualifications = COALESCE($10, qualifications),
            status = COALESCE($11, status),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $12
          RETURNING {STAFF_COLS}"
    )))
    .bind(id)
    .bind(b.employee_code.as_deref().map(str::trim))
    .bind(b.designation.as_deref().map(str::trim))
    .bind(b.department.as_deref().map(str::trim))
    .bind(b.campus_id.unwrap_or(None))
    .bind(b.joining_date)
    .bind(b.employment_type.as_deref())
    // `salary_monthly`: None = leave as-is; Some(None) should clear, but
    // COALESCE cannot clear — NULL means "keep". Clearing a salary is done
    // by setting it to 0 via the API; document that boundary.
    .bind(salary.unwrap_or(None))
    .bind(b.bank)
    .bind(b.qualifications)
    .bind(b.status.as_deref())
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "employee_code_taken"))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn delete_staff(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let res = sqlx::query("DELETE FROM staff_profiles WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ============================================================================
// Leave types
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct LeaveTypeRow {
    id: Uuid,
    tenant_id: Uuid,
    name: String,
    days_per_year: i32,
    carry_forward: bool,
    active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct LeaveTypeDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub days_per_year: i32,
    pub carry_forward: bool,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<LeaveTypeRow> for LeaveTypeDto {
    fn from(r: LeaveTypeRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            name: r.name,
            days_per_year: r.days_per_year,
            carry_forward: r.carry_forward,
            active: r.active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
pub struct CreateLeaveType {
    pub name: String,
    pub days_per_year: i32,
    pub carry_forward: Option<bool>,
    pub active: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct PatchLeaveType {
    pub name: Option<String>,
    pub days_per_year: Option<i32>,
    pub carry_forward: Option<bool>,
    pub active: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct LeaveTypeListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

async fn list_leave_types(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<LeaveTypeListQuery>,
) -> Result<Json<Vec<LeaveTypeDto>>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    // page() convention from sibling ERP handlers: default 50, max 100.
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, LeaveTypeRow>(
        "SELECT id, tenant_id, name, days_per_year, carry_forward, active, created_at, updated_at
           FROM staff_leave_types WHERE tenant_id = $1 ORDER BY name LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn create_leave_type(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateLeaveType>,
) -> Result<Json<LeaveTypeDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let name = b.name.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    if !(1..=365).contains(&b.days_per_year) {
        return Err(ApiError::Validation("days_per_year_out_of_range".into()));
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, LeaveTypeRow>(
        "INSERT INTO staff_leave_types (tenant_id, name, days_per_year, carry_forward, active)
         VALUES ($1, $2, $3, COALESCE($4, false), COALESCE($5, true))
         RETURNING id, tenant_id, name, days_per_year, carry_forward, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(name)
    .bind(b.days_per_year)
    .bind(b.carry_forward)
    .bind(b.active)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "leave_type_taken"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn patch_leave_type(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchLeaveType>,
) -> Result<Json<LeaveTypeDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(days) = b.days_per_year {
        if !(1..=365).contains(&days) {
            return Err(ApiError::Validation("days_per_year_out_of_range".into()));
        }
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, LeaveTypeRow>(
        "UPDATE staff_leave_types SET
            name = COALESCE($2, name),
            days_per_year = COALESCE($3, days_per_year),
            carry_forward = COALESCE($4, carry_forward),
            active = COALESCE($5, active),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $6
          RETURNING id, tenant_id, name, days_per_year, carry_forward, active, created_at, updated_at",
    )
    .bind(id)
    .bind(b.name.as_deref().map(str::trim))
    .bind(b.days_per_year)
    .bind(b.carry_forward)
    .bind(b.active)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "leave_type_taken"))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn delete_leave_type(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let res = sqlx::query("DELETE FROM staff_leave_types WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(dbe) = &e {
                if dbe.is_foreign_key_violation() {
                    return ApiError::Conflict("leave_type_in_use".into());
                }
            }
            ApiError::Internal(e.to_string())
        })?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ============================================================================
// Leaves (apply + decide)
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct LeaveRow {
    id: Uuid,
    tenant_id: Uuid,
    staff_profile_id: Uuid,
    leave_type_id: Uuid,
    starts_on: NaiveDate,
    ends_on: NaiveDate,
    reason: String,
    status: String,
    decided_by: Option<Uuid>,
    decided_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct LeaveDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub staff_profile_id: Uuid,
    pub leave_type_id: Uuid,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub reason: String,
    pub status: String,
    pub decided_by: Option<Uuid>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<LeaveRow> for LeaveDto {
    fn from(r: LeaveRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            staff_profile_id: r.staff_profile_id,
            leave_type_id: r.leave_type_id,
            starts_on: r.starts_on,
            ends_on: r.ends_on,
            reason: r.reason,
            status: r.status,
            decided_by: r.decided_by,
            decided_at: r.decided_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const LEAVE_COLS: &str = "id, tenant_id, staff_profile_id, leave_type_id, starts_on, ends_on, reason, status, decided_by, decided_at, created_at, updated_at";

#[derive(Deserialize)]
pub struct ApplyLeave {
    pub staff_profile_id: Uuid,
    pub leave_type_id: Uuid,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub reason: Option<String>,
}

#[derive(Deserialize)]
pub struct LeaveDecision {
    /// `approved` | `rejected` | `cancelled`.
    pub decision: String,
}

#[derive(Deserialize, Default)]
pub struct LeaveListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub staff_profile_id: Option<Uuid>,
    pub status: Option<String>,
}

async fn list_leaves(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<LeaveListQuery>,
) -> Result<Json<Vec<LeaveDto>>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(ref st) = q.status {
        if !matches!(
            st.as_str(),
            "pending" | "approved" | "rejected" | "cancelled"
        ) {
            return Err(ApiError::Validation("invalid_leave_status".into()));
        }
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, LeaveRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAVE_COLS} FROM staff_leaves
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR staff_profile_id = $2)
            AND ($3::text IS NULL OR status = $3)
          ORDER BY created_at DESC, id DESC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.staff_profile_id)
    .bind(q.status.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn apply_leave(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<ApplyLeave>,
) -> Result<Json<LeaveDto>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if b.ends_on < b.starts_on {
        return Err(ApiError::Validation("ends_on_before_starts_on".into()));
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let profile: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM staff_profiles WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(b.staff_profile_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let Some(profile_user_id) = profile else {
        return Err(ApiError::Validation("staff_profile_not_found".into()));
    };
    // Teach-level access is only enough to file one's OWN leave; filing on
    // behalf of another staff member is an HR-admin action. Without this, any
    // teacher could both forge and (via the overlap guard below) block a
    // colleague's application, and only HR can cancel it again.
    if profile_user_id != ctx.user_id {
        require_hr_admin(&ctx)?;
    }
    let leave_active: Option<bool> =
        sqlx::query_scalar("SELECT active FROM staff_leave_types WHERE id = $1 AND tenant_id = $2")
            .bind(b.leave_type_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    if leave_active.is_none() {
        return Err(ApiError::NotFound);
    }
    if !matches!(leave_active, Some(true)) {
        return Err(ApiError::Validation("leave_type_inactive".into()));
    }
    let reason = b.reason.unwrap_or_default();
    if reason.chars().count() > 2000 {
        return Err(ApiError::Validation("reason_too_long".into()));
    }
    // Overlap guard (app-level, index-friendly): reject if a pending/approved
    // leave for the same profile already covers any day in [starts_on, ends_on].
    // Equivalent to (starts_on, ends_on) OVERLAPS ($starts, $ends) for DATEs,
    // written as sargable range predicates so existing indexes apply.
    // Runs in the SAME tx as the INSERT below (no new migration); combined
    // with the staff_profiles FOR UPDATE above, concurrent applies for the
    // same profile serialize so the second sees the first's committed row.
    let overlap: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM staff_leaves
          WHERE tenant_id = $1 AND staff_profile_id = $2
            AND status IN ('pending', 'approved')
            AND starts_on <= $3 AND ends_on >= $4
          LIMIT 1 FOR UPDATE",
    )
    .bind(tenant)
    .bind(b.staff_profile_id)
    .bind(b.ends_on)
    .bind(b.starts_on)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if overlap.is_some() {
        return Err(ApiError::Conflict("leave_overlap".into()));
    }
    let row = sqlx::query_as::<_, LeaveRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO staff_leaves
            (tenant_id, staff_profile_id, leave_type_id, starts_on, ends_on, reason)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {LEAVE_COLS}"
    )))
    .bind(tenant)
    .bind(b.staff_profile_id)
    .bind(b.leave_type_id)
    .bind(b.starts_on)
    .bind(b.ends_on)
    .bind(reason.trim())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "leave_conflict"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn decide_leave(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<LeaveDecision>,
) -> Result<Json<LeaveDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if !matches!(b.decision.as_str(), "approved" | "rejected" | "cancelled") {
        return Err(ApiError::Validation("invalid_leave_decision".into()));
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM staff_leaves WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Row is locked FOR UPDATE above so the transition check + UPDATE below
    // cannot last-win interleaved concurrent decisions.
    let current = current.ok_or(ApiError::NotFound)?;
    let allowed = matches!(
        (current.as_str(), b.decision.as_str()),
        ("pending", "approved" | "rejected" | "cancelled") | ("approved", "cancelled")
    );
    if !allowed {
        return Err(ApiError::Conflict("leave_transition_invalid".into()));
    }
    let row = sqlx::query_as::<_, LeaveRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE staff_leaves SET status = $2, decided_by = $3, decided_at = now(), updated_at = now()
          WHERE id = $1 AND tenant_id = $4
          RETURNING {LEAVE_COLS}"
    )))
    .bind(id)
    .bind(b.decision.as_str())
    .bind(ctx.user_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

// ============================================================================
// Staff attendance (mark + list + summary)
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct StaffAttendanceRow {
    id: Uuid,
    tenant_id: Uuid,
    staff_profile_id: Uuid,
    marked_on: NaiveDate,
    status: String,
    marked_by: Option<Uuid>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct StaffAttendanceDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub staff_profile_id: Uuid,
    pub marked_on: NaiveDate,
    pub status: String,
    pub marked_by: Option<Uuid>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<StaffAttendanceRow> for StaffAttendanceDto {
    fn from(r: StaffAttendanceRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            staff_profile_id: r.staff_profile_id,
            marked_on: r.marked_on,
            status: r.status,
            marked_by: r.marked_by,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const ATTENDANCE_COLS: &str =
    "id, tenant_id, staff_profile_id, marked_on, status, marked_by, notes, created_at, updated_at";

#[derive(Deserialize)]
pub struct MarkAttendance {
    pub staff_profile_id: Uuid,
    pub marked_on: NaiveDate,
    pub status: String,
    pub notes: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct AttendanceListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub staff_profile_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub status: Option<String>,
}

fn validate_staff_attendance_status(v: &str) -> Result<(), ApiError> {
    if matches!(
        v,
        "present" | "absent" | "half_day" | "on_leave" | "holiday"
    ) {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_attendance_status".into()))
    }
}

async fn list_attendance(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AttendanceListQuery>,
) -> Result<Json<Vec<StaffAttendanceDto>>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(ref st) = q.status {
        validate_staff_attendance_status(st)?;
    }
    if let (Some(from), Some(to)) = (q.from, q.to) {
        if to < from {
            return Err(ApiError::Validation("to_before_from".into()));
        }
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, StaffAttendanceRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {ATTENDANCE_COLS} FROM staff_attendance
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR staff_profile_id = $2)
            AND ($3::date IS NULL OR marked_on >= $3)
            AND ($4::date IS NULL OR marked_on <= $4)
            AND ($5::text IS NULL OR status = $5)
          ORDER BY marked_on DESC, staff_profile_id, id
          LIMIT $6 OFFSET $7"
    )))
    .bind(tenant)
    .bind(q.staff_profile_id)
    .bind(q.from)
    .bind(q.to)
    .bind(q.status.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn mark_attendance(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<MarkAttendance>,
) -> Result<Json<StaffAttendanceDto>, ApiError> {
    require_hr_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    validate_staff_attendance_status(&b.status)?;
    if let Some(ref notes) = b.notes {
        if notes.chars().count() > 1000 {
            return Err(ApiError::Validation("notes_too_long".into()));
        }
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let profile: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM staff_profiles WHERE id = $1 AND tenant_id = $2")
            .bind(b.staff_profile_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    if profile.is_none() {
        return Err(ApiError::Validation("staff_profile_not_found".into()));
    }
    let row = sqlx::query_as::<_, StaffAttendanceRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO staff_attendance
            (tenant_id, staff_profile_id, marked_on, status, marked_by, notes)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, staff_profile_id, marked_on)
         DO UPDATE SET status = EXCLUDED.status,
                       marked_by = EXCLUDED.marked_by,
                       notes = EXCLUDED.notes,
                       updated_at = now()
         RETURNING {ATTENDANCE_COLS}"
    )))
    .bind(tenant)
    .bind(b.staff_profile_id)
    .bind(b.marked_on)
    .bind(b.status.as_str())
    .bind(ctx.user_id)
    .bind(b.notes.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "attendance_conflict"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

#[derive(Deserialize, Default)]
pub struct AttendanceSummaryQuery {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub staff_profile_id: Option<Uuid>,
}

#[derive(Serialize, Default)]
pub struct StatusCounts {
    pub present: i64,
    pub absent: i64,
    pub half_day: i64,
    pub on_leave: i64,
    pub holiday: i64,
}

impl StatusCounts {
    fn add(&mut self, status: &str, n: i64) {
        match status {
            "present" => self.present += n,
            "absent" => self.absent += n,
            "half_day" => self.half_day += n,
            "on_leave" => self.on_leave += n,
            "holiday" => self.holiday += n,
            _ => {}
        }
    }
}

#[derive(Serialize)]
pub struct StaffAttendanceBucket {
    pub staff_profile_id: Uuid,
    pub counts: StatusCounts,
}

#[derive(Serialize)]
pub struct AttendanceSummaryDto {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub totals: StatusCounts,
    pub by_staff: Vec<StaffAttendanceBucket>,
}

async fn attendance_summary(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AttendanceSummaryQuery>,
) -> Result<Json<AttendanceSummaryDto>, ApiError> {
    require_read_hr(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let (Some(from), Some(to)) = (q.from, q.to) {
        if to < from {
            return Err(ApiError::Validation("to_before_from".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT staff_profile_id, status, COUNT(*)::bigint AS n
           FROM staff_attendance
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR staff_profile_id = $2)
            AND ($3::date IS NULL OR marked_on >= $3)
            AND ($4::date IS NULL OR marked_on <= $4)
          GROUP BY staff_profile_id, status",
    )
    .bind(tenant)
    .bind(q.staff_profile_id)
    .bind(q.from)
    .bind(q.to)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut totals = StatusCounts::default();
    let mut per_staff: std::collections::BTreeMap<Uuid, StatusCounts> =
        std::collections::BTreeMap::new();
    for (profile_id, status, n) in rows {
        totals.add(&status, n);
        per_staff.entry(profile_id).or_default().add(&status, n);
    }
    Ok(Json(AttendanceSummaryDto {
        from: q.from,
        to: q.to,
        totals,
        by_staff: per_staff
            .into_iter()
            .map(|(staff_profile_id, counts)| StaffAttendanceBucket {
                staff_profile_id,
                counts,
            })
            .collect(),
    }))
}
