//! Phase 5 — offline exams, bulk marks entry, and report cards.
//!
//! Big orgs run pen-and-paper terms alongside online quizzes. This module backs
//! that flow:
//!   * `exams` — a term event (Mid-Term, Finals) with a draft → published lifecycle.
//!   * `exam_papers` — one schedulable paper per subject/batch with max/pass marks.
//!   * `exam_marks` — one row per (paper, student); bulk-upserted by staff.
//!   * `report_cards` — generated aggregates per (exam, student), published for
//!     students to view.
//!
//! Routes (all tenant-scoped under RLS via `db::begin_with_context`):
//!   * GET    /v1/exams                                  — list (any member)
//!   * POST   /v1/exams                                  — create (teach/grade/org)
//!   * GET    /v1/exams/{id}                             — detail (any member)
//!   * PATCH  /v1/exams/{id}                             — update (teach/grade/org)
//!   * DELETE /v1/exams/{id}                             — delete (teach/org)
//!   * GET    /v1/exams/{id}/papers                      — list papers (any member)
//!   * POST   /v1/exams/{id}/papers                      — add paper (teach/grade/org)
//!   * GET    /v1/exam-papers/{id}                       — paper detail (any member)
//!   * PATCH  /v1/exam-papers/{id}                       — update paper (teach/grade/org)
//!   * DELETE /v1/exam-papers/{id}                       — delete paper (teach/org)
//!   * GET    /v1/exam-papers/{id}/marks                  — list marks (grade/org)
//!   * PUT    /v1/exam-papers/{id}/marks                  — bulk upsert (grade/org)
//!   * POST   /v1/exams/{id}/publish                     — publish exam (grade/org)
//!   * GET    /v1/report-cards                           — list (staff all;
//!     others: published only, for an owned `student_profile_id`)
//!   * GET    /v1/report-cards/{id}                      — detail (staff all;
//!     others: published only, and only their own card)
//!   * POST   /v1/exams/{id}/report-cards/generate       — aggregate (grade/org)
//!   * POST   /v1/exams/{id}/report-cards/publish        — publish all (grade/org)
//!
//! Auth model mirrors `handlers::quizzes` / `handlers::gradebook`: writes need
//! `Teach`/`Grade`/`OrganizationManage`; marks and report generation need
//! `Grade` (teachers and TAs hold it) or org management. Students and parents
//! read only *published* report cards belonging to a student profile they own
//! (`student_profiles.user_id = caller`) or are a confirmed parent of via
//! `parent_links` — `Learn` callers can never read another student's results,
//! published or not.
//!
//! Numeric columns are `NUMERIC` in Postgres (`BigDecimal` on the wire of the
//! DB layer) and plain `f64` in the JSON API, converted with the same
//! parse-via-string helpers as the gradebook so one odd row can't 500 a list.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::types::BigDecimal;
use std::collections::HashMap;
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/exams", routing::get(list_exams).post(create_exam))
        .route(
            "/v1/exams/{id}",
            routing::get(get_exam).patch(patch_exam).delete(delete_exam),
        )
        .route(
            "/v1/exams/{id}/papers",
            routing::get(list_papers).post(create_paper),
        )
        .route(
            "/v1/exam-papers/{id}",
            routing::get(get_paper)
                .patch(patch_paper)
                .delete(delete_paper),
        )
        .route(
            "/v1/exam-papers/{id}/marks",
            routing::get(list_marks).put(bulk_upsert_marks),
        )
        .route("/v1/exams/{id}/publish", routing::post(publish_exam))
        .route("/v1/report-cards", routing::get(list_report_cards))
        .route("/v1/report-cards/{id}", routing::get(get_report_card))
        .route(
            "/v1/exams/{id}/report-cards/generate",
            routing::post(generate_report_cards),
        )
        .route(
            "/v1/exams/{id}/report-cards/publish",
            routing::post(publish_report_cards),
        )
}

// --- auth + small helpers (same model as quizzes.rs / gradebook.rs) ---

fn require_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Any staff write: teacher, grader (TA), or org management.
fn require_staff_write(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_grade() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Marks / report-card writes: grading authority or org management.
fn require_grader(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_grade() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Destructive exam-structure writes: teaching authority or org management.
fn require_teacher(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn integrity_err(e: sqlx::Error, conflict_code: &str) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict(conflict_code.into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

fn bd_to_f64(v: &BigDecimal) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0)
}

/// Round to the two decimals the `percentage` column stores, so ranking and
/// the persisted value can never disagree about a tie.
fn round2(v: f64) -> f64 {
    if v.is_finite() {
        (v * 100.0).round() / 100.0
    } else {
        v
    }
}

fn f64_to_bd(v: f64) -> Result<BigDecimal, ApiError> {
    if !v.is_finite() {
        return Err(ApiError::Validation("numeric_not_finite".into()));
    }
    BigDecimal::from_str(&v.to_string()).map_err(|_| ApiError::Validation("numeric_invalid".into()))
}

#[derive(Deserialize, Default)]
struct PageQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    /// Optional status filter for exam listing.
    #[serde(default)]
    status: Option<String>,
}

fn page(q: &PageQuery) -> (i64, i64) {
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    (limit, offset)
}

fn validate_exam_status(s: &str) -> Result<(), ApiError> {
    if matches!(
        s,
        "draft" | "scheduled" | "ongoing" | "published" | "archived"
    ) {
        Ok(())
    } else {
        Err(ApiError::Validation(format!("invalid exam status `{s}`")))
    }
}

// --- rows ---

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct ExamRow {
    id: Uuid,
    tenant_id: Uuid,
    academic_year_id: Option<Uuid>,
    term_id: Option<Uuid>,
    name: String,
    starts_on: chrono::NaiveDate,
    ends_on: chrono::NaiveDate,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct ExamPaperRow {
    id: Uuid,
    tenant_id: Uuid,
    exam_id: Uuid,
    subject: String,
    batch_id: Option<Uuid>,
    max_marks: BigDecimal,
    pass_marks: BigDecimal,
    exam_on: chrono::DateTime<chrono::Utc>,
    room_id: Option<Uuid>,
    syllabus: serde_json::Value,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct ExamMarkRow {
    id: Uuid,
    tenant_id: Uuid,
    exam_paper_id: Uuid,
    student_profile_id: Uuid,
    marks_obtained: Option<BigDecimal>,
    grade: Option<String>,
    is_absent: bool,
    remarks: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct ReportCardRow {
    id: Uuid,
    tenant_id: Uuid,
    exam_id: Uuid,
    student_profile_id: Uuid,
    total_obtained: BigDecimal,
    total_max: BigDecimal,
    percentage: BigDecimal,
    rank: Option<i32>,
    result: String,
    published: bool,
    published_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

// --- DTOs ---

#[derive(Serialize)]
struct ExamDto {
    id: Uuid,
    tenant_id: Uuid,
    academic_year_id: Option<Uuid>,
    term_id: Option<Uuid>,
    name: String,
    starts_on: chrono::NaiveDate,
    ends_on: chrono::NaiveDate,
    status: String,
    paper_count: i64,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct ExamPaperDto {
    id: Uuid,
    exam_id: Uuid,
    subject: String,
    batch_id: Option<Uuid>,
    max_marks: f64,
    pass_marks: f64,
    exam_on: chrono::DateTime<chrono::Utc>,
    room_id: Option<Uuid>,
    syllabus: serde_json::Value,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct ExamMarkDto {
    id: Uuid,
    exam_paper_id: Uuid,
    student_profile_id: Uuid,
    marks_obtained: Option<f64>,
    grade: Option<String>,
    is_absent: bool,
    remarks: Option<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct ReportCardDto {
    id: Uuid,
    exam_id: Uuid,
    student_profile_id: Uuid,
    total_obtained: f64,
    total_max: f64,
    percentage: f64,
    rank: Option<i32>,
    result: String,
    published: bool,
    published_at: Option<chrono::DateTime<chrono::Utc>>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

fn paper_dto(r: ExamPaperRow) -> ExamPaperDto {
    ExamPaperDto {
        id: r.id,
        exam_id: r.exam_id,
        subject: r.subject,
        batch_id: r.batch_id,
        max_marks: bd_to_f64(&r.max_marks),
        pass_marks: bd_to_f64(&r.pass_marks),
        exam_on: r.exam_on,
        room_id: r.room_id,
        syllabus: r.syllabus,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

fn mark_dto(r: ExamMarkRow) -> ExamMarkDto {
    ExamMarkDto {
        id: r.id,
        exam_paper_id: r.exam_paper_id,
        student_profile_id: r.student_profile_id,
        marks_obtained: r.marks_obtained.as_ref().map(bd_to_f64),
        grade: r.grade,
        is_absent: r.is_absent,
        remarks: r.remarks,
        updated_at: r.updated_at,
    }
}

fn card_dto(r: ReportCardRow) -> ReportCardDto {
    ReportCardDto {
        id: r.id,
        exam_id: r.exam_id,
        student_profile_id: r.student_profile_id,
        total_obtained: bd_to_f64(&r.total_obtained),
        total_max: bd_to_f64(&r.total_max),
        percentage: bd_to_f64(&r.percentage),
        rank: r.rank,
        result: r.result,
        published: r.published,
        published_at: r.published_at,
        updated_at: r.updated_at,
    }
}

// --- exams ---

#[derive(Deserialize)]
struct CreateExam {
    name: String,
    #[serde(default)]
    academic_year_id: Option<Uuid>,
    #[serde(default)]
    term_id: Option<Uuid>,
    starts_on: chrono::NaiveDate,
    ends_on: chrono::NaiveDate,
    #[serde(default = "default_exam_status")]
    status: String,
}

fn default_exam_status() -> String {
    "draft".into()
}

#[derive(Deserialize)]
struct PatchExam {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    academic_year_id: Option<Option<Uuid>>,
    #[serde(default)]
    term_id: Option<Option<Uuid>>,
    #[serde(default)]
    starts_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    ends_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    status: Option<String>,
}

async fn list_exams(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<ExamDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    if let Some(st) = &q.status {
        validate_exam_status(st)?;
    }
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<ExamRow> = sqlx::query_as(
        "SELECT id, tenant_id, academic_year_id, term_id, name, starts_on, ends_on, \
                 status, created_at, updated_at \
           FROM exams WHERE tenant_id = $1 \
           AND ($3::text IS NULL OR status = $3::text) \
           ORDER BY starts_on DESC, created_at DESC LIMIT $2 OFFSET $4",
    )
    .bind(tenant)
    .bind(limit)
    .bind(q.status.clone())
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    // One grouped count for the whole page instead of a round-trip per exam.
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let counts: Vec<(Uuid, i64)> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT exam_id, COUNT(*) FROM exam_papers \
             WHERE exam_id = ANY($1) AND tenant_id = $2 GROUP BY exam_id",
        )
        .bind(&ids)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    let count_of: HashMap<Uuid, i64> = counts.into_iter().collect();
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let count = count_of.get(&r.id).copied().unwrap_or(0);
        out.push(ExamDto {
            id: r.id,
            tenant_id: r.tenant_id,
            academic_year_id: r.academic_year_id,
            term_id: r.term_id,
            name: r.name,
            starts_on: r.starts_on,
            ends_on: r.ends_on,
            status: r.status,
            paper_count: count,
            created_at: r.created_at,
            updated_at: r.updated_at,
        });
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

async fn create_exam(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateExam>,
) -> Result<Json<ExamDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    if name.chars().count() > 200 {
        return Err(ApiError::Validation("name_too_long".into()));
    }
    validate_exam_status(&body.status)?;
    if body.starts_on > body.ends_on {
        return Err(ApiError::Validation("starts_on_after_ends_on".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: ExamRow = sqlx::query_as(
        "INSERT INTO exams (tenant_id, academic_year_id, term_id, name, starts_on, ends_on, status) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, tenant_id, academic_year_id, term_id, name, starts_on, ends_on, \
                    status, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.academic_year_id)
    .bind(body.term_id)
    .bind(name)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .bind(body.status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ExamDto {
        id: r.id,
        tenant_id: r.tenant_id,
        academic_year_id: r.academic_year_id,
        term_id: r.term_id,
        name: r.name,
        starts_on: r.starts_on,
        ends_on: r.ends_on,
        status: r.status,
        paper_count: 0,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }))
}

async fn fetch_exam(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<(ExamRow, i64)>, ApiError> {
    let row: Option<ExamRow> = sqlx::query_as(
        "SELECT id, tenant_id, academic_year_id, term_id, name, starts_on, ends_on, \
                 status, created_at, updated_at \
           FROM exams WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let Some(r) = row else { return Ok(None) };
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM exam_papers WHERE exam_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(Some((r, count)))
}

async fn get_exam(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ExamDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let (r, count) = fetch_exam(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ExamDto {
        id: r.id,
        tenant_id: r.tenant_id,
        academic_year_id: r.academic_year_id,
        term_id: r.term_id,
        name: r.name,
        starts_on: r.starts_on,
        ends_on: r.ends_on,
        status: r.status,
        paper_count: count,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }))
}

async fn patch_exam(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchExam>,
) -> Result<Json<ExamDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if let Some(st) = &body.status {
        validate_exam_status(st)?;
    }
    if let Some(n) = &body.name {
        if n.trim().is_empty() {
            return Err(ApiError::Validation("name_required".into()));
        }
        if n.chars().count() > 200 {
            return Err(ApiError::Validation("name_too_long".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let (existing, _) = fetch_exam(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .unwrap_or(&existing.name);
    let starts_on = body.starts_on.unwrap_or(existing.starts_on);
    let ends_on = body.ends_on.unwrap_or(existing.ends_on);
    if starts_on > ends_on {
        return Err(ApiError::Validation("starts_on_after_ends_on".into()));
    }
    // Double-Option dance: outer None = field absent, Some(inner) = new value.
    let academic_year_id = body.academic_year_id.unwrap_or(existing.academic_year_id);
    let term_id = body.term_id.unwrap_or(existing.term_id);
    let status = body.status.as_deref().unwrap_or(&existing.status);
    let r: ExamRow = sqlx::query_as(
        "UPDATE exams SET academic_year_id=$2, term_id=$3, name=$4, starts_on=$5, \
                         ends_on=$6, status=$7, updated_at=now() \
         WHERE id=$1 AND tenant_id=$8 \
         RETURNING id, tenant_id, academic_year_id, term_id, name, starts_on, ends_on, \
                    status, created_at, updated_at",
    )
    .bind(id)
    .bind(academic_year_id)
    .bind(term_id)
    .bind(name)
    .bind(starts_on)
    .bind(ends_on)
    .bind(status)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM exam_papers WHERE exam_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ExamDto {
        id: r.id,
        tenant_id: r.tenant_id,
        academic_year_id: r.academic_year_id,
        term_id: r.term_id,
        name: r.name,
        starts_on: r.starts_on,
        ends_on: r.ends_on,
        status: r.status,
        paper_count: count,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }))
}

async fn delete_exam(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM exams WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish_exam(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ExamDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_grader(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Lock the exam row FOR UPDATE at tx start so concurrent publish vs
    // generate serialize (same pattern as generate/publish_report_cards).
    sqlx::query("SELECT id FROM exams WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let (existing, paper_count) = fetch_exam(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if paper_count == 0 {
        return Err(ApiError::Validation("exam_has_no_papers".into()));
    }
    let r: ExamRow = sqlx::query_as(
        "UPDATE exams SET status='published', updated_at=now() \
         WHERE id=$1 AND tenant_id=$2 \
         RETURNING id, tenant_id, academic_year_id, term_id, name, starts_on, ends_on, \
                    status, created_at, updated_at",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ExamDto {
        id: r.id,
        tenant_id: r.tenant_id,
        academic_year_id: r.academic_year_id,
        term_id: r.term_id,
        name: existing.name.clone(),
        starts_on: r.starts_on,
        ends_on: r.ends_on,
        status: r.status,
        paper_count,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }))
}

// --- papers ---

#[derive(Deserialize)]
struct CreatePaper {
    subject: String,
    #[serde(default)]
    batch_id: Option<Uuid>,
    max_marks: f64,
    #[serde(default)]
    pass_marks: f64,
    exam_on: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    room_id: Option<Uuid>,
    #[serde(default = "default_syllabus")]
    syllabus: serde_json::Value,
}

fn default_syllabus() -> serde_json::Value {
    serde_json::json!({})
}

#[derive(Deserialize, Default)]
struct PatchPaper {
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    batch_id: Option<Option<Uuid>>,
    #[serde(default)]
    max_marks: Option<f64>,
    #[serde(default)]
    pass_marks: Option<f64>,
    #[serde(default)]
    exam_on: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    room_id: Option<Option<Uuid>>,
    #[serde(default)]
    syllabus: Option<serde_json::Value>,
}

fn validate_marks_pair(max: f64, pass: f64) -> Result<(), ApiError> {
    if !(max.is_finite() && pass.is_finite()) {
        return Err(ApiError::Validation("marks_not_finite".into()));
    }
    if max <= 0.0 {
        return Err(ApiError::Validation("max_marks_must_be_positive".into()));
    }
    if pass < 0.0 {
        return Err(ApiError::Validation("pass_marks_negative".into()));
    }
    if pass > max {
        return Err(ApiError::Validation("pass_marks_exceeds_max".into()));
    }
    Ok(())
}

async fn fetch_paper(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<ExamPaperRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, exam_id, subject, batch_id, max_marks, pass_marks, \
                 exam_on, room_id, syllabus, created_at, updated_at \
           FROM exam_papers WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn list_papers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(exam_id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<ExamPaperDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_exam(&mut tx, tenant, exam_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows: Vec<ExamPaperRow> = sqlx::query_as(
        "SELECT id, tenant_id, exam_id, subject, batch_id, max_marks, pass_marks, \
                 exam_on, room_id, syllabus, created_at, updated_at \
           FROM exam_papers WHERE exam_id = $1 AND tenant_id = $2 \
           ORDER BY exam_on ASC, subject ASC LIMIT $3 OFFSET $4",
    )
    .bind(exam_id)
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(paper_dto).collect()))
}

async fn create_paper(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(exam_id): Path<Uuid>,
    Json(body): Json<CreatePaper>,
) -> Result<Json<ExamPaperDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let subject = body.subject.trim();
    if subject.is_empty() {
        return Err(ApiError::Validation("subject_required".into()));
    }
    if subject.chars().count() > 200 {
        return Err(ApiError::Validation("subject_too_long".into()));
    }
    validate_marks_pair(body.max_marks, body.pass_marks)?;
    if !body.syllabus.is_object() && !body.syllabus.is_array() && !body.syllabus.is_null() {
        return Err(ApiError::Validation("syllabus_must_be_json".into()));
    }
    let max_bd = f64_to_bd(body.max_marks)?;
    let pass_bd = f64_to_bd(body.pass_marks)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_exam(&mut tx, tenant, exam_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let r: ExamPaperRow = sqlx::query_as(
        "INSERT INTO exam_papers \
            (tenant_id, exam_id, subject, batch_id, max_marks, pass_marks, exam_on, room_id, syllabus) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) \
         RETURNING id, tenant_id, exam_id, subject, batch_id, max_marks, pass_marks, \
                    exam_on, room_id, syllabus, created_at, updated_at",
    )
    .bind(tenant)
    .bind(exam_id)
    .bind(subject)
    .bind(body.batch_id)
    .bind(max_bd)
    .bind(pass_bd)
    .bind(body.exam_on)
    .bind(body.room_id)
    .bind(body.syllabus)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(paper_dto(r)))
}

async fn get_paper(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ExamPaperDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_paper(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(paper_dto(r)))
}

async fn patch_paper(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchPaper>,
) -> Result<Json<ExamPaperDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if let Some(subj) = &body.subject {
        if subj.trim().is_empty() {
            return Err(ApiError::Validation("subject_required".into()));
        }
        if subj.chars().count() > 200 {
            return Err(ApiError::Validation("subject_too_long".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let existing = fetch_paper(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let cur_max = bd_to_f64(&existing.max_marks);
    let cur_pass = bd_to_f64(&existing.pass_marks);
    let new_max = body.max_marks.unwrap_or(cur_max);
    let new_pass = body.pass_marks.unwrap_or(cur_pass);
    validate_marks_pair(new_max, new_pass)?;
    // Shrinking max_marks below an already-entered score would silently
    // invalidate stored marks — refuse instead of corrupting history.
    // `marks_obtained` is NUMERIC, so MAX() must be decoded as `BigDecimal`:
    // asking sqlx for an `f64` here fails the type-compatibility check and
    // 500s as soon as a single mark exists.
    let entered_max: Option<BigDecimal> = sqlx::query_scalar(
        "SELECT MAX(marks_obtained) FROM exam_marks WHERE exam_paper_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(top) = entered_max {
        if new_max < bd_to_f64(&top) {
            return Err(ApiError::Validation("max_below_entered_marks".into()));
        }
    }
    let subject = body
        .subject
        .as_deref()
        .map(str::trim)
        .unwrap_or(&existing.subject);
    let batch_id = body.batch_id.unwrap_or(existing.batch_id);
    let room_id = body.room_id.unwrap_or(existing.room_id);
    let exam_on = body.exam_on.unwrap_or(existing.exam_on);
    let syllabus = body.syllabus.unwrap_or(existing.syllabus);
    let r: ExamPaperRow = sqlx::query_as(
        "UPDATE exam_papers SET subject=$2, batch_id=$3, max_marks=$4, pass_marks=$5, \
                                exam_on=$6, room_id=$7, syllabus=$8, updated_at=now() \
         WHERE id=$1 AND tenant_id=$9 \
         RETURNING id, tenant_id, exam_id, subject, batch_id, max_marks, pass_marks, \
                    exam_on, room_id, syllabus, created_at, updated_at",
    )
    .bind(id)
    .bind(subject)
    .bind(batch_id)
    .bind(f64_to_bd(new_max)?)
    .bind(f64_to_bd(new_pass)?)
    .bind(exam_on)
    .bind(room_id)
    .bind(syllabus)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(paper_dto(r)))
}

async fn delete_paper(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM exam_papers WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- marks (bulk upsert) ---

#[derive(Deserialize)]
struct MarkEntry {
    student_profile_id: Uuid,
    #[serde(default)]
    marks_obtained: Option<f64>,
    #[serde(default)]
    grade: Option<String>,
    #[serde(default)]
    is_absent: bool,
    #[serde(default)]
    remarks: Option<String>,
}

async fn list_marks(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(paper_id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<ExamMarkDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_grader(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_paper(&mut tx, tenant, paper_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows: Vec<ExamMarkRow> = sqlx::query_as(
        "SELECT id, tenant_id, exam_paper_id, student_profile_id, marks_obtained, \
                 grade, is_absent, remarks, created_at, updated_at \
           FROM exam_marks WHERE exam_paper_id = $1 AND tenant_id = $2 \
           ORDER BY created_at ASC LIMIT $3 OFFSET $4",
    )
    .bind(paper_id)
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(mark_dto).collect()))
}

async fn bulk_upsert_marks(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(paper_id): Path<Uuid>,
    Json(entries): Json<Vec<MarkEntry>>,
) -> Result<Json<Vec<ExamMarkDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_grader(&ctx)?;
    if entries.is_empty() {
        return Err(ApiError::Validation("marks_empty".into()));
    }
    if entries.len() > 500 {
        return Err(ApiError::Validation("marks_batch_too_large".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let paper = fetch_paper(&mut tx, tenant, paper_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let max = bd_to_f64(&paper.max_marks);
    let mut seen = std::collections::HashSet::new();
    for e in &entries {
        if !seen.insert(e.student_profile_id) {
            return Err(ApiError::Validation("duplicate_student_in_batch".into()));
        }
        if let Some(g) = &e.grade {
            if g.chars().count() > 16 {
                return Err(ApiError::Validation("grade_too_long".into()));
            }
        }
        if let Some(r) = &e.remarks {
            if r.chars().count() > 1000 {
                return Err(ApiError::Validation("remarks_too_long".into()));
            }
        }
        match (e.is_absent, e.marks_obtained) {
            (true, Some(_)) => {
                return Err(ApiError::Validation("absent_with_marks".into()));
            }
            (false, Some(m)) => {
                if !m.is_finite() || m < 0.0 {
                    return Err(ApiError::Validation("marks_negative".into()));
                }
                if m > max {
                    return Err(ApiError::Validation("marks_exceeds_max".into()));
                }
            }
            (false, None) => {
                return Err(ApiError::Validation("marks_required_when_present".into()));
            }
            (true, None) => {}
        }
    }
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let marks_bd = e.marks_obtained.map(f64_to_bd).transpose()?;
        let r: ExamMarkRow = sqlx::query_as(
            "INSERT INTO exam_marks \
                (tenant_id, exam_paper_id, student_profile_id, marks_obtained, grade, is_absent, remarks) \
             VALUES ($1,$2,$3,$4,$5,$6,$7) \
             ON CONFLICT (tenant_id, exam_paper_id, student_profile_id) DO UPDATE SET \
                marks_obtained = EXCLUDED.marks_obtained, grade = EXCLUDED.grade, \
                is_absent = EXCLUDED.is_absent, remarks = EXCLUDED.remarks, \
                updated_at = now() \
             RETURNING id, tenant_id, exam_paper_id, student_profile_id, marks_obtained, \
                       grade, is_absent, remarks, created_at, updated_at",
        )
        .bind(tenant)
        .bind(paper_id)
        .bind(e.student_profile_id)
        .bind(marks_bd)
        .bind(e.grade)
        .bind(e.is_absent)
        .bind(e.remarks)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, "already_exists"))?;
        out.push(mark_dto(r));
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

// --- report cards ---

#[derive(Deserialize, Default)]
struct ReportCardQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    exam_id: Option<Uuid>,
    #[serde(default)]
    student_profile_id: Option<Uuid>,
    #[serde(default)]
    published: Option<bool>,
}

fn can_view_all_cards(ctx: &RequestContext) -> bool {
    ctx.can_grade() || ctx.can_teach() || ctx.can_manage_organization()
}

/// Whether a non-staff caller may read this student's results: they are either
/// the student themselves or a confirmed parent of that student, in this
/// tenant. Report-card RLS is tenant-wide, so without this check any member
/// could read any classmate's published card by id.
async fn caller_owns_profile(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
    student_profile_id: Uuid,
) -> Result<bool, ApiError> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
            SELECT 1 FROM student_profiles sp \
             LEFT JOIN parent_links pl \
                    ON pl.tenant_id = sp.tenant_id AND pl.student_user_id = sp.user_id \
            WHERE sp.id = $3 AND sp.tenant_id = $1 \
              AND (sp.user_id = $2 OR pl.parent_user_id = $2))",
    )
    .bind(tenant)
    .bind(user_id)
    .bind(student_profile_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)
}

async fn list_report_cards(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ReportCardQuery>,
) -> Result<Json<Vec<ReportCardDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let staff = can_view_all_cards(&ctx);
    // Non-staff callers must scope to one student AND only ever see published
    // cards — this is the student/parent report view, not an enumeration API.
    let scoped_profile = match (staff, q.student_profile_id) {
        (true, _) => None,
        (false, Some(sid)) => Some(sid),
        (false, None) => return Err(ApiError::Validation("student_profile_id_required".into())),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // ...and that one student must be the caller themselves or their child.
    if let Some(sid) = scoped_profile {
        let owned = caller_owns_profile(&mut tx, tenant, ctx.user_id, sid).await?;
        if !owned {
            return Err(ApiError::Forbidden);
        }
    }
    let rows: Vec<ReportCardRow> = sqlx::query_as(
        "SELECT id, tenant_id, exam_id, student_profile_id, total_obtained, total_max, \
                 percentage, rank, result, published, published_at, created_at, updated_at \
           FROM report_cards WHERE tenant_id = $1 \
           AND ($3::uuid IS NULL OR exam_id = $3::uuid) \
           AND ($4::uuid IS NULL OR student_profile_id = $4::uuid) \
           AND ($5::bool IS NULL OR published = $5::bool) \
           AND ($6::bool = true OR published = true) \
           ORDER BY updated_at DESC LIMIT $2 OFFSET $7",
    )
    .bind(tenant)
    .bind(limit)
    .bind(q.exam_id)
    .bind(q.student_profile_id)
    .bind(q.published)
    .bind(staff)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(card_dto).collect()))
}

async fn get_report_card(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ReportCardDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let staff = can_view_all_cards(&ctx);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: Option<ReportCardRow> = sqlx::query_as(
        "SELECT id, tenant_id, exam_id, student_profile_id, total_obtained, total_max, \
                 percentage, rank, result, published, published_at, created_at, updated_at \
           FROM report_cards WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let r = r.ok_or(ApiError::NotFound)?;
    // Non-staff callers see a card only when it is published AND it belongs to
    // them (or to their child) — 404, not 403, so neither existence nor
    // ownership leaks before results are released.
    if !staff {
        let visible = r.published
            && caller_owns_profile(&mut tx, tenant, ctx.user_id, r.student_profile_id).await?;
        if !visible {
            return Err(ApiError::NotFound);
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(card_dto(r)))
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct GenerateMarkRow {
    student_profile_id: Uuid,
    marks_obtained: Option<BigDecimal>,
    is_absent: bool,
    max_marks: BigDecimal,
    pass_marks: BigDecimal,
}

/// Aggregate one exam into per-student report cards.
///
/// Totals cover the papers the student actually has a mark row for (absent
/// counts as 0 obtained against the paper's full max). A student `fail`s when
/// any attempted paper scores below its `pass_marks`; `withheld` when any
/// paper is absent/unattempted or there are no papers at all. Ranks are dense
/// (1,2,2,3) by percentage desc. Regeneration refreshes totals/rank/result but
/// never flips the `published` flag — releasing results is the explicit
/// publish endpoint below.
async fn generate_report_cards(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(exam_id): Path<Uuid>,
) -> Result<Json<Vec<ReportCardDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_grader(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Lock the exam row FOR UPDATE at tx start so concurrent generate vs
    // publish serialize instead of interleaving aggregates with status flips.
    sqlx::query("SELECT id FROM exams WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(exam_id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if fetch_exam(&mut tx, tenant, exam_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let papers: Vec<(Uuid, BigDecimal)> = sqlx::query_as(
        "SELECT id, max_marks FROM exam_papers WHERE exam_id = $1 AND tenant_id = $2",
    )
    .bind(exam_id)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    if papers.is_empty() {
        return Err(ApiError::Validation("exam_has_no_papers".into()));
    }
    let paper_ids: Vec<Uuid> = papers.iter().map(|(id, _)| *id).collect();
    let marks: Vec<GenerateMarkRow> = sqlx::query_as(
        "SELECT m.student_profile_id, m.marks_obtained, m.is_absent, \
                 p.max_marks, p.pass_marks \
           FROM exam_marks m JOIN exam_papers p ON p.id = m.exam_paper_id \
          WHERE m.exam_paper_id = ANY($1) AND m.tenant_id = $2",
    )
    .bind(&paper_ids)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    #[derive(Default)]
    struct Agg {
        obtained: f64,
        max: f64,
        failed: bool,
        absent: bool,
    }
    let mut by_student: HashMap<Uuid, Agg> = HashMap::new();
    for m in &marks {
        let a = by_student.entry(m.student_profile_id).or_default();
        let mx = bd_to_f64(&m.max_marks);
        let ps = bd_to_f64(&m.pass_marks);
        a.max += mx;
        if m.is_absent || m.marks_obtained.is_none() {
            a.absent = true;
        } else {
            let got = bd_to_f64(
                m.marks_obtained
                    .as_ref()
                    .ok_or_else(|| ApiError::Validation("marks_missing".into()))?,
            );
            a.obtained += got;
            if got < ps {
                a.failed = true;
            }
        }
    }
    // Students missing a row for any paper are withheld (incomplete record).
    let paper_count = papers.len() as i64;
    let row_counts: Vec<(Uuid, i64)> = {
        let mut c: HashMap<Uuid, i64> = HashMap::new();
        for m in &marks {
            *c.entry(m.student_profile_id).or_default() += 1;
        }
        c.into_iter().collect()
    };
    let row_count_of: HashMap<Uuid, i64> = row_counts.into_iter().collect();

    // Dense rank by percentage desc. Percentages are rounded once, to the two
    // decimals the `percentage` column actually stores, so the sort key, the
    // tie test and the stored value all agree: two students whose totals are
    // mathematically equal but accumulated in a different f64 order must not
    // land on different ranks.
    let mut pct_of: HashMap<Uuid, f64> = HashMap::new();
    for (sid, a) in &by_student {
        let pct = if a.max > 0.0 {
            a.obtained / a.max * 100.0
        } else {
            0.0
        };
        pct_of.insert(*sid, round2(pct));
    }
    let mut ordered: Vec<Uuid> = by_student.keys().copied().collect();
    ordered.sort_by(|a, b| {
        pct_of[b]
            .partial_cmp(&pct_of[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut rank_of: HashMap<Uuid, i32> = HashMap::new();
    let mut last_pct: Option<f64> = None;
    let mut rank: i32 = 0;
    for sid in ordered {
        let p = pct_of[&sid];
        if last_pct.is_none_or(|lp| p != lp) {
            rank += 1;
            last_pct = Some(p);
        }
        rank_of.insert(sid, rank);
    }

    let mut out = Vec::with_capacity(by_student.len());
    for (sid, a) in &by_student {
        let incomplete = a.absent || row_count_of.get(sid).copied().unwrap_or(0) < paper_count;
        let result = if incomplete {
            "withheld"
        } else if a.failed {
            "fail"
        } else {
            "pass"
        };
        let pct = pct_of[sid].clamp(0.0, 100.0);
        let r: ReportCardRow = sqlx::query_as(
            "INSERT INTO report_cards \
                (tenant_id, exam_id, student_profile_id, total_obtained, total_max, \
                 percentage, rank, result) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
             ON CONFLICT (tenant_id, exam_id, student_profile_id) DO UPDATE SET \
                total_obtained = EXCLUDED.total_obtained, total_max = EXCLUDED.total_max, \
                percentage = EXCLUDED.percentage, rank = EXCLUDED.rank, \
                result = EXCLUDED.result, updated_at = now() \
             RETURNING id, tenant_id, exam_id, student_profile_id, total_obtained, total_max, \
                       percentage, rank, result, published, published_at, created_at, updated_at",
        )
        .bind(tenant)
        .bind(exam_id)
        .bind(*sid)
        .bind(f64_to_bd(a.obtained)?)
        .bind(f64_to_bd(a.max)?)
        .bind(f64_to_bd(pct)?)
        .bind(rank_of[sid])
        .bind(result)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        out.push(card_dto(r));
    }
    tx.commit().await.map_err(internal)?;
    out.sort_by_key(|c| c.rank.unwrap_or(i32::MAX));
    Ok(Json(out))
}

async fn publish_report_cards(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(exam_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_grader(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Lock the exam row FOR UPDATE at tx start (see generate_report_cards)
    // so publish cannot interleave with an in-flight generate.
    sqlx::query("SELECT id FROM exams WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(exam_id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if fetch_exam(&mut tx, tenant, exam_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let res = sqlx::query(
        "UPDATE report_cards SET published = true, published_at = now(), updated_at = now() \
         WHERE exam_id = $1 AND tenant_id = $2",
    )
    .bind(exam_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    // Publishing results releases the exam itself when it was still scheduled.
    sqlx::query(
        "UPDATE exams SET status = 'published', updated_at = now() \
         WHERE id = $1 AND tenant_id = $2 AND status IN ('draft','scheduled','ongoing')",
    )
    .bind(exam_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        serde_json::json!({ "published": res.rows_affected() }),
    ))
}

#[cfg(test)]
mod tests {
    use super::round2;

    #[test]
    fn round2_collapses_accumulation_order_differences() {
        // The same marks summed in a different order differ in the last ulp...
        let a = 0.1_f64 + 0.2 + 0.3;
        let b = 0.3_f64 + 0.2 + 0.1;
        assert_ne!(a, b);
        // ...but both describe the same stored percentage, so the dense-rank
        // tie test must treat them as equal.
        assert_eq!(round2(a), round2(b));
    }

    #[test]
    fn round2_keeps_two_decimals() {
        assert_eq!(round2(33.333_333), 33.33);
        assert_eq!(round2(66.666_666), 66.67);
        assert_eq!(round2(100.0), 100.0);
        assert_eq!(round2(0.0), 0.0);
    }

    #[test]
    fn round2_passes_through_non_finite() {
        assert!(round2(f64::NAN).is_nan());
        assert_eq!(round2(f64::INFINITY), f64::INFINITY);
    }
}
