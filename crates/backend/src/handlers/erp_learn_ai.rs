// crates/backend/src/handlers/erp_learn_ai.rs
//! Phase B: Learning AI. AI-assisted rubric feedback drafts, adaptive
//! learning paths, at-risk signals, skill taxonomy + content tagging,
//! micro flash-cards with SM-2 spaced repetition, XP + leaderboard,
//! accessibility alternates and a translation cache.
//!
//! Auth shape mirrors `handlers::erp_foundation`: every handler extracts
//! `Extension<RequestContext>` and scopes all reads/writes to `ctx.tenant_id`
//! under RLS. Capability gates per surface:
//!   * feedback drafts  — Teach / Grade
//!   * adaptive paths   — Learn (own) + Teach (any student)
//!   * at-risk signals  — MembersManage / OrganizationManage
//!   * skill taxonomy   — Teach
//!   * micro cards      — authoring Teach; reading Learn or Teach
//!   * SRS              — Learn or Teach (own schedule)
//!   * XP               — any active tenant member
//!   * a11y alternates  — Teach
//!   * translations     — Teach
//!
//! All AI output here is a DETERMINISTIC STUB (rule engine v1) so the same
//! input always yields the same draft/translation; real model calls are a
//! later phase. `xp_events` reuses the existing gamification table
//! (20260610000034) — this module only uses the `meta` column added by
//! migration 20260912000002.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::BigDecimal;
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

/// axum's `Query` (serde_urlencoded) does not support `#[serde(flatten)]`, so
/// composite list queries carry explicit limit/offset fields instead.
fn page_of(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(50).clamp(1, 100),
        offset.unwrap_or(0).max(0),
    )
}

fn page(q: &Pagination) -> (i64, i64) {
    page_of(q.limit, q.offset)
}

fn req_text(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(trimmed.to_string())
}

fn opt_text(value: Option<&str>, max_chars: usize) -> Result<Option<String>, ApiError> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => {
            if v.chars().count() > max_chars {
                Err(ApiError::Validation("text_too_long".into()))
            } else {
                Ok(Some(v.to_string()))
            }
        }
    }
}

/// Codes/slugs are stored lowercase-url-safe so they stay unique per tenant.
fn req_slug(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let slug = slugger::slugify(value.trim());
    if slug.is_empty() {
        return Err(ApiError::Validation(format!("{field}_invalid")));
    }
    if slug.len() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(slug)
}

fn req_lang(value: Option<&str>) -> Result<String, ApiError> {
    let lang = value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("en");
    if lang.chars().count() > 16 {
        return Err(ApiError::Validation("lang_too_long".into()));
    }
    Ok(lang.to_lowercase())
}

fn req_enum(value: &str, allowed: &[&str], field: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if allowed.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!(
            "invalid {field} '{v}' (expected one of {})",
            allowed.join("/")
        )))
    }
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
            Some("23503") if on_delete => return ApiError::Conflict("still_referenced".into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

// NUMERIC columns travel as BigDecimal; the JSON API exposes plain f64.
fn bd_to_f64(v: &BigDecimal) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0)
}

fn f64_to_bd(v: f64) -> Result<BigDecimal, ApiError> {
    if !v.is_finite() {
        return Err(ApiError::Validation("numeric_invalid".into()));
    }
    BigDecimal::from_str(&format!("{v:.2}"))
        .map_err(|_| ApiError::Validation("numeric_invalid".into()))
}

// ---------------------------------------------------------------------------
// Auth guards
// ---------------------------------------------------------------------------

fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Rubric feedback drafts: teachers and graders.
fn require_feedback(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_grade() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_teach(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// At-risk signals: admissions/office staff and org admins.
fn require_at_risk(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_members() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_learn(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.has_capability(core_types::Capability::Learn) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Micro-card + SRS reads: learners study them, staff need to see the same
/// deck they author. Mirrors `require_ai_user` in `handlers::erp_ai_gateway`.
fn require_learn_or_teach(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.has_capability(core_types::Capability::Learn) || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Verify that a teacher-supplied target user actually belongs to this tenant.
/// `users` is a global table, so the FK on `adaptive_paths.student_user_id`
/// alone would happily accept a foreign-tenant id.
async fn ensure_tenant_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    let exists: Option<bool> = sqlx::query_scalar(
        "SELECT true FROM tenant_memberships
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(tenant)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    if exists.unwrap_or(false) {
        Ok(())
    } else {
        Err(ApiError::Validation("student_not_found".into()))
    }
}

/// Adaptive paths: learners see/act on their own path; teachers may target any
/// student. Returns the user id the operation applies to.
fn adaptive_target(ctx: &RequestContext, requested: Option<Uuid>) -> Result<Uuid, ApiError> {
    if ctx.can_teach() {
        return Ok(requested.unwrap_or(ctx.user_id));
    }
    require_learn(ctx)?;
    if requested.is_some_and(|id| id != ctx.user_id) {
        return Err(ApiError::Forbidden);
    }
    Ok(ctx.user_id)
}

// ===========================================================================
// Rubric feedback drafts
// ===========================================================================

#[derive(Debug, sqlx::FromRow)]
struct FeedbackDraftRow {
    id: Uuid,
    tenant_id: Uuid,
    submission_id: Uuid,
    rubric: Value,
    ai_summary: String,
    strengths: Value,
    gaps: Value,
    next: Value,
    confidence: BigDecimal,
    status: String,
    teacher_override: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct FeedbackDraftDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub submission_id: Uuid,
    pub rubric: Value,
    pub ai_summary: String,
    pub strengths: Value,
    pub gaps: Value,
    pub next: Value,
    pub confidence: f64,
    pub status: String,
    pub teacher_override: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<FeedbackDraftRow> for FeedbackDraftDto {
    fn from(r: FeedbackDraftRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            submission_id: r.submission_id,
            rubric: r.rubric,
            ai_summary: r.ai_summary,
            strengths: r.strengths,
            gaps: r.gaps,
            next: r.next,
            confidence: bd_to_f64(&r.confidence),
            status: r.status,
            teacher_override: r.teacher_override,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const FEEDBACK_COLS: &str = "id, tenant_id, submission_id, rubric, ai_summary,
    strengths, gaps, next, confidence, status, teacher_override, created_at, updated_at";

#[derive(Deserialize)]
pub struct DraftFeedbackBody {
    pub submission_id: Uuid,
    pub rubric: Value,
}

#[derive(Deserialize, Default)]
pub struct ApproveFeedbackBody {
    #[serde(default)]
    pub teacher_override: Option<bool>,
}

/// Deterministic stub: extract per-criterion ratios from the rubric JSON and
/// classify >=80% as strengths, <=50% as gaps. Same input => same draft.
fn stub_feedback(rubric: &Value) -> (String, Value, Value, Value, f64) {
    let items: Vec<&Value> = match rubric.as_array() {
        Some(arr) => arr.iter().collect(),
        None => rubric
            .get("criteria")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().collect())
            .unwrap_or_default(),
    };

    let criterion_name = |item: &Value| -> String {
        ["name", "label", "criterion", "title", "id"]
            .iter()
            .find_map(|k| item.get(*k).and_then(Value::as_str))
            .unwrap_or("criterion")
            .trim()
            .to_string()
    };
    let criterion_ratio = |item: &Value| -> Option<f64> {
        let score = ["score", "points", "value"]
            .iter()
            .find_map(|k| item.get(*k).and_then(Value::as_f64))?;
        let max = ["max", "max_points", "max_score", "out_of"]
            .iter()
            .find_map(|k| item.get(*k).and_then(Value::as_f64))?;
        if max <= 0.0 {
            return None;
        }
        Some(score / max)
    };

    let mut strengths: Vec<Value> = Vec::new();
    let mut gaps: Vec<Value> = Vec::new();
    for item in &items {
        let Some(ratio) = criterion_ratio(item) else {
            continue;
        };
        let name = criterion_name(item);
        let pct = (ratio * 100.0).round();
        if ratio >= 0.8 {
            strengths.push(json!({ "criterion": name, "score_pct": pct }));
        } else if ratio <= 0.5 {
            gaps.push(json!({ "criterion": name, "score_pct": pct }));
        }
    }

    let next: Vec<Value> = if !gaps.is_empty() {
        gaps.iter()
            .take(3)
            .map(|g| {
                let name = g
                    .get("criterion")
                    .and_then(Value::as_str)
                    .unwrap_or("skill");
                json!(format!(
                    "Re-practice '{name}' with a targeted micro-card set"
                ))
            })
            .collect()
    } else if !strengths.is_empty() {
        vec![
            json!("Extend with an enrichment task"),
            json!("Attempt the challenge quiz"),
        ]
    } else {
        vec![json!("Review rubric criteria manually")]
    };

    let summary = format!(
        "Draft feedback across {} rubric criteria: {} strengths, {} gaps \
         (deterministic AI stub — teacher review required).",
        items.len(),
        strengths.len(),
        gaps.len()
    );
    (
        summary,
        Value::Array(strengths),
        Value::Array(gaps),
        Value::Array(next),
        35.0,
    )
}

async fn fetch_feedback_draft(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<FeedbackDraftRow>, ApiError> {
    sqlx::query_as::<_, FeedbackDraftRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {FEEDBACK_COLS} FROM rubric_feedback_drafts
          WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// Look the draft up by its natural key `(tenant_id, submission_id)` — the
/// upsert target — rather than by the draft's own primary key.
async fn fetch_feedback_draft_by_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    submission_id: Uuid,
) -> Result<Option<FeedbackDraftRow>, ApiError> {
    sqlx::query_as::<_, FeedbackDraftRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {FEEDBACK_COLS} FROM rubric_feedback_drafts
          WHERE submission_id = $1 AND tenant_id = $2"
    )))
    .bind(submission_id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// POST /v1/learn/feedback/draft — generate (or regenerate) the deterministic
/// stub draft for a submission's rubric. Finalized (approved/sent) drafts are
/// never silently overwritten.
async fn create_feedback_draft(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<DraftFeedbackBody>,
) -> Result<Json<FeedbackDraftDto>, ApiError> {
    require_feedback(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (ai_summary, strengths, gaps, next, confidence) = stub_feedback(&body.rubric);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if let Some(existing) =
        fetch_feedback_draft_by_submission(&mut tx, tenant, body.submission_id).await?
    {
        if existing.status != "draft" {
            return Err(ApiError::Conflict("feedback_already_finalized".into()));
        }
    }
    // The `WHERE` on the conflict target makes the guard race-proof: a draft
    // finalized between the check and the upsert matches no row, and the
    // resulting `None` is reported as the same 409.
    let row = sqlx::query_as::<_, FeedbackDraftRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO rubric_feedback_drafts
            (tenant_id, submission_id, rubric, ai_summary, strengths, gaps, next,
             confidence, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (tenant_id, submission_id) DO UPDATE SET
             rubric = EXCLUDED.rubric,
             ai_summary = EXCLUDED.ai_summary,
             strengths = EXCLUDED.strengths,
             gaps = EXCLUDED.gaps,
             next = EXCLUDED.next,
             confidence = EXCLUDED.confidence,
             status = 'draft',
             teacher_override = FALSE,
             updated_at = now()
         WHERE rubric_feedback_drafts.status = 'draft'
         RETURNING {FEEDBACK_COLS}"
    )))
    .bind(tenant)
    .bind(body.submission_id)
    .bind(&body.rubric)
    .bind(&ai_summary)
    .bind(&strengths)
    .bind(&gaps)
    .bind(&next)
    .bind(f64_to_bd(confidence)?)
    .bind(ctx.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| ApiError::Conflict("feedback_already_finalized".into()))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into()))
}

/// GET /v1/learn/feedback/{id}
async fn get_feedback_draft(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<FeedbackDraftDto>, ApiError> {
    require_feedback(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_feedback_draft(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into()))
}

async fn set_feedback_status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    body: Option<Json<ApproveFeedbackBody>>,
    from: &[&str],
    to: &str,
) -> Result<Json<FeedbackDraftDto>, ApiError> {
    require_feedback(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_feedback_draft(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !from.contains(&current.status.as_str()) {
        return Err(ApiError::Conflict(format!(
            "invalid_transition_{}_to_{to}",
            current.status
        )));
    }
    let override_flag = body
        .as_ref()
        .and_then(|j| j.teacher_override)
        .unwrap_or(current.teacher_override);
    let row = sqlx::query_as::<_, FeedbackDraftRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE rubric_feedback_drafts
            SET status = $3, teacher_override = $4, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {FEEDBACK_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(to)
    .bind(override_flag)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into()))
}

/// POST /v1/learn/feedback/{id}/approve — draft -> approved.
async fn approve_feedback_draft(
    state: State<AppState>,
    ctx: Extension<RequestContext>,
    path: Path<Uuid>,
    body: Option<Json<ApproveFeedbackBody>>,
) -> Result<Json<FeedbackDraftDto>, ApiError> {
    set_feedback_status(state, ctx, path, body, &["draft", "approved"], "approved").await
}

/// POST /v1/learn/feedback/{id}/send — approved -> sent.
async fn send_feedback_draft(
    state: State<AppState>,
    ctx: Extension<RequestContext>,
    path: Path<Uuid>,
    body: Option<Json<ApproveFeedbackBody>>,
) -> Result<Json<FeedbackDraftDto>, ApiError> {
    set_feedback_status(state, ctx, path, body, &["approved"], "sent").await
}

// ===========================================================================
// Adaptive paths (rule engine v1)
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AdaptivePathDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_user_id: Uuid,
    pub course_id: Uuid,
    pub current_step: i32,
    pub path: Value,
    pub mastery: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const ADAPTIVE_COLS: &str = "id, tenant_id, student_user_id, course_id, current_step,
    path, mastery, created_at, updated_at";

#[derive(Deserialize, Default)]
struct AdaptiveListQuery {
    #[serde(default)]
    course_id: Option<Uuid>,
    #[serde(default)]
    student_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct AdaptivePathBody {
    pub course_id: Uuid,
    #[serde(default)]
    pub student_id: Option<Uuid>,
}

/// Last submitted quiz percentage for (student, course), if any.
async fn last_quiz_pct(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    course_id: Uuid,
    user_id: Uuid,
) -> Result<Option<f64>, ApiError> {
    let row: Option<(Option<i32>, Option<i32>)> = sqlx::query_as(
        "SELECT qa.score_points, qa.max_points
           FROM quiz_attempts qa
           JOIN quizzes q ON q.id = qa.quiz_id
          WHERE q.tenant_id = $1 AND q.course_id = $2 AND qa.user_id = $3
            AND qa.submitted_at IS NOT NULL
          ORDER BY qa.submitted_at DESC
          LIMIT 1",
    )
    .bind(tenant)
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(row.and_then(|(score, max)| match (score, max) {
        (Some(s), Some(m)) if m > 0 => Some(s as f64 / m as f64 * 100.0),
        _ => None,
    }))
}

/// GET /v1/learn/adaptive — learners: own paths; teachers: any student.
async fn get_adaptive(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AdaptiveListQuery>,
) -> Result<Json<Vec<AdaptivePathDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let student_filter = if ctx.can_teach() {
        q.student_id
    } else {
        require_learn(&ctx)?;
        Some(ctx.user_id)
    };
    let (limit, offset) = page_of(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if let Some(student_id) = student_filter.filter(|id| *id != ctx.user_id) {
        ensure_tenant_member(&mut tx, tenant, student_id).await?;
    }
    let rows = sqlx::query_as::<_, AdaptivePathDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {ADAPTIVE_COLS} FROM adaptive_paths
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR course_id = $2)
            AND ($3::uuid IS NULL OR student_user_id = $3)
          ORDER BY updated_at DESC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.course_id)
    .bind(student_filter)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

/// POST /v1/learn/adaptive — run the v1 rule engine for one (student, course):
/// no quiz yet -> diagnostic; last quiz < 60% -> remedial-first path;
/// otherwise advance the current step.
async fn post_adaptive(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<AdaptivePathBody>,
) -> Result<Json<AdaptivePathDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let student = adaptive_target(&ctx, body.student_id)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if student != ctx.user_id {
        ensure_tenant_member(&mut tx, tenant, student).await?;
    }

    let last = last_quiz_pct(&mut tx, tenant, body.course_id, student).await?;
    let (path, mastery, current_step) = match last {
        None => (
            json!([
                { "step": 0, "kind": "diagnostic", "action": "Take the course diagnostic quiz", "reason": "no quiz attempts yet" },
                { "step": 1, "kind": "practice", "action": "Review lesson examples", "reason": "establish a baseline" }
            ]),
            json!({ "rule": "v1", "last_quiz_pct": null }),
            0,
        ),
        Some(p) if p < 60.0 => (
            json!([
                { "step": 0, "kind": "remedial", "action": "Revisit prerequisite lessons and redo their micro cards", "reason": format!("last quiz score {p:.0}% is below the 60% threshold") },
                { "step": 1, "kind": "practice", "action": "Complete the remedial practice set", "reason": "reinforce weak topics" },
                { "step": 2, "kind": "retry", "action": "Retake the graded quiz", "reason": "demonstrate mastery" }
            ]),
            json!({ "rule": "v1", "last_quiz_pct": p }),
            0,
        ),
        Some(p) => {
            let prev: i32 = sqlx::query_scalar(
                "SELECT current_step FROM adaptive_paths
                  WHERE tenant_id = $1 AND student_user_id = $2 AND course_id = $3",
            )
            .bind(tenant)
            .bind(student)
            .bind(body.course_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .unwrap_or(0);
            (
                json!([
                    { "step": prev + 1, "kind": "advance", "action": "Continue to the next lesson", "reason": format!("last quiz score {p:.0}% meets the mastery bar") },
                    { "step": prev + 2, "kind": "challenge", "action": "Attempt the challenge quiz", "reason": "extend mastery" },
                    { "step": prev + 3, "kind": "enrichment", "action": "Explore enrichment material", "reason": "deepen understanding" }
                ]),
                json!({ "rule": "v1", "last_quiz_pct": p }),
                prev + 1,
            )
        }
    };

    let row = sqlx::query_as::<_, AdaptivePathDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO adaptive_paths
            (tenant_id, student_user_id, course_id, current_step, path, mastery)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, student_user_id, course_id) DO UPDATE SET
             current_step = EXCLUDED.current_step,
             path = EXCLUDED.path,
             mastery = EXCLUDED.mastery,
             updated_at = now()
         RETURNING {ADAPTIVE_COLS}"
    )))
    .bind(tenant)
    .bind(student)
    .bind(body.course_id)
    .bind(current_step)
    .bind(&path)
    .bind(&mastery)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ===========================================================================
// At-risk signals (rules v1)
// ===========================================================================

#[derive(Debug, sqlx::FromRow)]
struct AtRiskRow {
    id: Uuid,
    tenant_id: Uuid,
    student_profile_id: Uuid,
    score: BigDecimal,
    reasons: Value,
    level: String,
    computed_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct AtRiskSignalDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_profile_id: Uuid,
    pub score: f64,
    pub reasons: Value,
    pub level: String,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<AtRiskRow> for AtRiskSignalDto {
    fn from(r: AtRiskRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            student_profile_id: r.student_profile_id,
            score: bd_to_f64(&r.score),
            reasons: r.reasons,
            level: r.level,
            computed_at: r.computed_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize, Default)]
struct AtRiskListQuery {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

/// GET /v1/learn/at-risk — current signals, worst first.
async fn list_at_risk(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AtRiskListQuery>,
) -> Result<Json<Vec<AtRiskSignalDto>>, ApiError> {
    require_at_risk(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let level = match q.level.as_deref() {
        None | Some("") => None,
        Some(v) => Some(req_enum(
            v,
            &["none", "watch", "support", "urgent"],
            "level",
        )?),
    };
    let (limit, offset) = page_of(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, AtRiskRow>(
        "SELECT id, tenant_id, student_profile_id, score, reasons, level,
                computed_at, updated_at
           FROM at_risk_signals
          WHERE tenant_id = $1 AND ($2::text IS NULL OR level = $2)
          ORDER BY score DESC, updated_at DESC
          LIMIT $3 OFFSET $4",
    )
    .bind(tenant)
    .bind(level)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[derive(Debug, Serialize)]
pub struct AtRiskRecomputeResult {
    pub recomputed: i64,
    pub truncated: bool,
    pub signals: Vec<AtRiskSignalDto>,
}

/// Attendance % per student over live sessions held in the last 30 days for
/// that student's own active courses. Students for whom no session was held
/// are absent from the map (the rule does not apply to them).
async fn attendance_pct_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_ids: &[Uuid],
) -> Result<HashMap<Uuid, f64>, ApiError> {
    let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT cm.user_id,
                COUNT(DISTINCT ls.id) AS held,
                COUNT(DISTINCT ls.id) FILTER (WHERE a.session_id IS NOT NULL) AS attended
           FROM course_memberships cm
           JOIN live_sessions ls
             ON ls.tenant_id = cm.tenant_id AND ls.course_id = cm.course_id
            AND ls.status = 'ended'
            AND ls.starts_at > now() - INTERVAL '30 days'
           LEFT JOIN attendance a
             ON a.tenant_id = cm.tenant_id AND a.session_id = ls.id
            AND a.user_id = cm.user_id AND a.total_seconds > 0
          WHERE cm.tenant_id = $1 AND cm.user_id = ANY($2)
            AND cm.role = 'student' AND cm.status = 'active'
          GROUP BY cm.user_id",
    )
    .bind(tenant)
    .bind(user_ids.to_vec())
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .filter(|(_, held, _)| *held > 0)
        .map(|(user_id, held, attended)| (user_id, attended as f64 / held as f64 * 100.0))
        .collect())
}

/// Published quizzes (last 90 days) in each student's active courses with no
/// submitted attempt by that student. Students with none are absent.
async fn missed_quiz_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_ids: &[Uuid],
) -> Result<HashMap<Uuid, i64>, ApiError> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT cm.user_id, COUNT(DISTINCT q.id) AS missed
           FROM course_memberships cm
           JOIN quizzes q
             ON q.tenant_id = cm.tenant_id AND q.course_id = cm.course_id
            AND q.status = 'published'
            AND q.created_at > now() - INTERVAL '90 days'
          WHERE cm.tenant_id = $1 AND cm.user_id = ANY($2)
            AND cm.role = 'student' AND cm.status = 'active'
            AND NOT EXISTS (
                SELECT 1 FROM quiz_attempts qa
                 WHERE qa.quiz_id = q.id AND qa.user_id = cm.user_id
                   AND qa.submitted_at IS NOT NULL)
          GROUP BY cm.user_id",
    )
    .bind(tenant)
    .bind(user_ids.to_vec())
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(rows.into_iter().collect())
}

/// Student profiles carrying an overdue invoice (explicit `overdue` status, or
/// past due with an outstanding balance).
async fn fees_overdue_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    profile_ids: &[Uuid],
) -> Result<HashSet<Uuid>, ApiError> {
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT student_profile_id FROM invoices
          WHERE tenant_id = $1 AND student_profile_id = ANY($2)
            AND (status = 'overdue'
                 OR (due_on < CURRENT_DATE AND balance > 0
                     AND status IN ('issued', 'partial')))",
    )
    .bind(tenant)
    .bind(profile_ids.to_vec())
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(rows.into_iter().collect())
}

fn risk_level(score: f64) -> &'static str {
    if score >= 75.0 {
        "urgent"
    } else if score >= 50.0 {
        "support"
    } else if score >= 25.0 {
        "watch"
    } else {
        "none"
    }
}

/// POST /v1/learn/at-risk/recompute — run rules v1 over active student
/// profiles in batches of 100 (hard cap 1000 students per run):
/// attendance < 75% (+45), >= 2 missed quizzes (+35), fees overdue (+30).
///
/// Each batch is its own short transaction and aggregates the three rule
/// inputs once for the whole batch, so a full run costs a handful of
/// statements per 100 students instead of one round-trip per rule per student.
async fn recompute_at_risk(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<AtRiskRecomputeResult>, ApiError> {
    require_at_risk(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    const BATCH: i64 = 100;
    const MAX_STUDENTS: i64 = 1000;

    let mut offset = 0i64;
    let mut recomputed = 0i64;
    let mut truncated = false;
    let mut signals: Vec<AtRiskSignalDto> = Vec::new();

    loop {
        let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        // Read one row past the page: whether students remain is otherwise
        // unknowable at the cap, and a run over exactly MAX_STUDENTS students
        // is complete, not truncated.
        let mut profiles: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, user_id FROM student_profiles
              WHERE tenant_id = $1 AND status = 'active'
              ORDER BY created_at, id
              LIMIT $2 OFFSET $3",
        )
        .bind(tenant)
        .bind(BATCH + 1)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let has_more = profiles.len() as i64 > BATCH;
        profiles.truncate(BATCH as usize);
        if profiles.is_empty() {
            tx.commit().await.map_err(internal)?;
            break;
        }

        let profile_ids: Vec<Uuid> = profiles.iter().map(|(id, _)| *id).collect();
        let user_ids: Vec<Uuid> = profiles.iter().map(|(_, user_id)| *user_id).collect();
        let attendance = attendance_pct_batch(&mut tx, tenant, &user_ids).await?;
        let missed_quizzes = missed_quiz_batch(&mut tx, tenant, &user_ids).await?;
        let overdue = fees_overdue_batch(&mut tx, tenant, &profile_ids).await?;

        for &(profile_id, user_id) in &profiles {
            let mut reasons: Vec<Value> = Vec::new();
            let mut score = 0.0_f64;
            if let Some(pct) = attendance.get(&user_id).copied().filter(|p| *p < 75.0) {
                score += 45.0;
                reasons.push(json!({ "code": "attendance_low", "attendance_pct": (pct * 10.0).round() / 10.0 }));
            }
            let missed = missed_quizzes.get(&user_id).copied().unwrap_or(0);
            if missed >= 2 {
                score += 35.0;
                reasons.push(json!({ "code": "missed_quizzes", "count": missed }));
            }
            if overdue.contains(&profile_id) {
                score += 30.0;
                reasons.push(json!({ "code": "fees_overdue" }));
            }
            let score = score.min(100.0);

            let row = sqlx::query_as::<_, AtRiskRow>(
                "INSERT INTO at_risk_signals
                    (tenant_id, student_profile_id, score, reasons, level, computed_at)
                 VALUES ($1, $2, $3, $4, $5, now())
                 ON CONFLICT (tenant_id, student_profile_id) DO UPDATE SET
                     score = EXCLUDED.score,
                     reasons = EXCLUDED.reasons,
                     level = EXCLUDED.level,
                     computed_at = now(),
                     updated_at = now()
                 RETURNING id, tenant_id, student_profile_id, score, reasons, level,
                           computed_at, updated_at",
            )
            .bind(tenant)
            .bind(profile_id)
            .bind(f64_to_bd(score)?)
            .bind(json!(reasons))
            .bind(risk_level(score))
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            signals.push(row.into());
            recomputed += 1;
        }
        tx.commit().await.map_err(internal)?;

        if recomputed >= MAX_STUDENTS {
            truncated = has_more;
            break;
        }
        if !has_more {
            break;
        }
        offset += BATCH;
    }

    Ok(Json(AtRiskRecomputeResult {
        recomputed,
        truncated,
        signals,
    }))
}

// ===========================================================================
// Skill taxonomy + content tagging
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SkillDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub code: String,
    pub name: String,
    pub level: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const SKILL_COLS: &str = "id, tenant_id, code, name, level, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateSkill {
    pub name: String,
    pub code: String,
    #[serde(default = "default_skill_level")]
    pub level: i32,
}

#[derive(Deserialize, Default)]
pub struct PatchSkill {
    pub name: Option<String>,
    pub code: Option<String>,
    pub level: Option<i32>,
}

fn default_skill_level() -> i32 {
    1
}

async fn fetch_skill(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<SkillDto>, ApiError> {
    sqlx::query_as::<_, SkillDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {SKILL_COLS} FROM skill_taxonomy WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

fn validate_skill_level(level: i32) -> Result<i32, ApiError> {
    if (1..=10).contains(&level) {
        Ok(level)
    } else {
        Err(ApiError::Validation("level_out_of_range".into()))
    }
}

async fn create_skill(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateSkill>,
) -> Result<Json<SkillDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_text(&body.name, "name", 200)?;
    let code = req_slug(&body.code, "code", 64)?;
    let level = validate_skill_level(body.level)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, SkillDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO skill_taxonomy (tenant_id, code, name, level)
         VALUES ($1, $2, $3, $4)
         RETURNING {SKILL_COLS}"
    )))
    .bind(tenant)
    .bind(&code)
    .bind(&name)
    .bind(level)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_skills(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<SkillDto>>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, SkillDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {SKILL_COLS} FROM skill_taxonomy WHERE tenant_id = $1
          ORDER BY level ASC, code ASC LIMIT $2 OFFSET $3"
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

async fn get_skill(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<SkillDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_skill(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_skill(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchSkill>,
) -> Result<Json<SkillDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|v| req_text(v, "name", 200))
        .transpose()?;
    let code = body
        .code
        .as_deref()
        .map(|v| req_slug(v, "code", 64))
        .transpose()?;
    let level = body.level.map(validate_skill_level).transpose()?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_skill(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let row = sqlx::query_as::<_, SkillDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE skill_taxonomy SET code = $3, name = $4, level = $5, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {SKILL_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(code.unwrap_or(current.code))
    .bind(name.unwrap_or(current.name))
    .bind(level.unwrap_or(current.level))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_skill(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM skill_taxonomy WHERE id = $1 AND tenant_id = $2")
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

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SkillTagDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub lesson_id: Uuid,
    pub skill_code: String,
    pub weight: f64,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct SkillTagRow {
    id: Uuid,
    tenant_id: Uuid,
    course_id: Uuid,
    lesson_id: Uuid,
    skill_code: String,
    weight: BigDecimal,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<SkillTagRow> for SkillTagDto {
    fn from(r: SkillTagRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            course_id: r.course_id,
            lesson_id: r.lesson_id,
            skill_code: r.skill_code,
            weight: bd_to_f64(&r.weight),
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
pub struct TagContentBody {
    pub course_id: Uuid,
    pub lesson_id: Uuid,
    pub text: String,
}

fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.len() < 3 {
        return 0;
    }
    haystack.matches(needle).count()
}

/// POST /v1/learn/tag — keyword tagger stub: every taxonomy skill whose code or
/// name occurs in the supplied text gets an (upserted) tag whose weight is the
/// occurrence count (same input => same weights).
async fn tag_content(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<TagContentBody>,
) -> Result<Json<Vec<SkillTagDto>>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let text = body.text.to_lowercase();

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let skills: Vec<(String, String)> = sqlx::query_as(
        "SELECT code, name FROM skill_taxonomy WHERE tenant_id = $1 ORDER BY code LIMIT 500",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    let mut tagged: Vec<SkillTagDto> = Vec::new();
    for (code, name) in skills {
        let hits = count_occurrences(&text, &code) + count_occurrences(&text, &name.to_lowercase());
        if hits == 0 {
            continue;
        }
        let weight = (hits as f64).min(10.0);
        let row = sqlx::query_as::<_, SkillTagRow>(
            "INSERT INTO content_skill_tags
                (tenant_id, course_id, lesson_id, skill_code, weight)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (tenant_id, course_id, lesson_id, skill_code) DO UPDATE SET
                 weight = EXCLUDED.weight,
                 updated_at = now()
             RETURNING id, tenant_id, course_id, lesson_id, skill_code, weight, updated_at",
        )
        .bind(tenant)
        .bind(body.course_id)
        .bind(body.lesson_id)
        .bind(&code)
        .bind(f64_to_bd(weight)?)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        tagged.push(row.into());
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(tagged))
}

// ===========================================================================
// Micro cards + SM-2 spaced repetition
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct MicroCardDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Option<Uuid>,
    pub lesson_id: Option<Uuid>,
    pub front: String,
    pub back: String,
    pub media_key: Option<String>,
    pub position: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const CARD_COLS: &str = "id, tenant_id, course_id, lesson_id, front, back, media_key,
    position, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateMicroCard {
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub course_id: Option<Uuid>,
    #[serde(default)]
    pub lesson_id: Option<Uuid>,
    #[serde(default)]
    pub media_key: Option<String>,
    #[serde(default)]
    pub position: i32,
}

#[derive(Deserialize, Default)]
pub struct PatchMicroCard {
    pub front: Option<String>,
    pub back: Option<String>,
    pub media_key: Option<String>,
    pub position: Option<i32>,
}

#[derive(Deserialize, Default)]
struct CardListQuery {
    #[serde(default)]
    course_id: Option<Uuid>,
    #[serde(default)]
    lesson_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn validate_card_sides(front: &str, back: &str) -> Result<(String, String), ApiError> {
    let front = req_text(front, "front", 2000)?;
    let back = req_text(back, "back", 4000)?;
    Ok((front, back))
}

async fn fetch_card(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<MicroCardDto>, ApiError> {
    sqlx::query_as::<_, MicroCardDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {CARD_COLS} FROM micro_cards WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_micro_card(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateMicroCard>,
) -> Result<Json<MicroCardDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (front, back) = validate_card_sides(&body.front, &body.back)?;
    if body.position < 0 {
        return Err(ApiError::Validation("position_negative".into()));
    }
    let media_key = body
        .media_key
        .as_deref()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty());
    if let Some(key) = media_key {
        if key.chars().count() > 1024 {
            return Err(ApiError::Validation("media_key_too_long".into()));
        }
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, MicroCardDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO micro_cards
            (tenant_id, course_id, lesson_id, front, back, media_key, position)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING {CARD_COLS}"
    )))
    .bind(tenant)
    .bind(body.course_id)
    .bind(body.lesson_id)
    .bind(&front)
    .bind(&back)
    .bind(media_key)
    .bind(body.position)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_micro_cards(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<CardListQuery>,
) -> Result<Json<Vec<MicroCardDto>>, ApiError> {
    require_learn_or_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page_of(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, MicroCardDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {CARD_COLS} FROM micro_cards
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR course_id = $2)
            AND ($3::uuid IS NULL OR lesson_id = $3)
          ORDER BY position ASC, created_at ASC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.course_id)
    .bind(q.lesson_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_micro_card(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<MicroCardDto>, ApiError> {
    require_learn_or_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_card(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_micro_card(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchMicroCard>,
) -> Result<Json<MicroCardDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_card(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let (front, back) = validate_card_sides(
        body.front.as_deref().unwrap_or(&current.front),
        body.back.as_deref().unwrap_or(&current.back),
    )?;
    let position = body.position.unwrap_or(current.position);
    if position < 0 {
        return Err(ApiError::Validation("position_negative".into()));
    }
    let media_key = match body.media_key.as_deref() {
        Some(v) => Some(v.trim()).filter(|v| !v.is_empty()).map(String::from),
        None => current.media_key,
    };
    let row = sqlx::query_as::<_, MicroCardDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE micro_cards SET front = $3, back = $4, media_key = $5, position = $6,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {CARD_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(&front)
    .bind(&back)
    .bind(media_key)
    .bind(position)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_micro_card(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // SRS schedules cascade with the card (ON DELETE CASCADE).
    let res = sqlx::query("DELETE FROM micro_cards WHERE id = $1 AND tenant_id = $2")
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

// --- SRS (SM-2) ---

#[derive(Debug, sqlx::FromRow)]
struct SrsRow {
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    card_id: Uuid,
    ease: BigDecimal,
    interval_days: i32,
    reps: i32,
    lapses: i32,
    due_on: chrono::NaiveDate,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct SrsScheduleDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub card_id: Uuid,
    pub ease: f64,
    pub interval_days: i32,
    pub reps: i32,
    pub lapses: i32,
    pub due_on: chrono::NaiveDate,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<SrsRow> for SrsScheduleDto {
    fn from(r: SrsRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            user_id: r.user_id,
            card_id: r.card_id,
            ease: bd_to_f64(&r.ease),
            interval_days: r.interval_days,
            reps: r.reps,
            lapses: r.lapses,
            due_on: r.due_on,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DueCardDto {
    pub schedule_id: Uuid,
    pub card_id: Uuid,
    pub course_id: Option<Uuid>,
    pub lesson_id: Option<Uuid>,
    pub front: String,
    pub back: String,
    pub ease: f64,
    pub interval_days: i32,
    pub reps: i32,
    pub lapses: i32,
    pub due_on: chrono::NaiveDate,
}

#[derive(Debug, sqlx::FromRow)]
struct DueCardRow {
    schedule_id: Uuid,
    card_id: Uuid,
    course_id: Option<Uuid>,
    lesson_id: Option<Uuid>,
    front: String,
    back: String,
    ease: BigDecimal,
    interval_days: i32,
    reps: i32,
    lapses: i32,
    due_on: chrono::NaiveDate,
}

impl From<DueCardRow> for DueCardDto {
    fn from(r: DueCardRow) -> Self {
        Self {
            schedule_id: r.schedule_id,
            card_id: r.card_id,
            course_id: r.course_id,
            lesson_id: r.lesson_id,
            front: r.front,
            back: r.back,
            ease: bd_to_f64(&r.ease),
            interval_days: r.interval_days,
            reps: r.reps,
            lapses: r.lapses,
            due_on: r.due_on,
        }
    }
}

#[derive(Deserialize)]
pub struct SrsReviewBody {
    pub card_id: Uuid,
    pub quality: i32,
}

/// GET /v1/learn/srs/due — the caller's cards due today or earlier.
async fn srs_due(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<DueCardDto>>, ApiError> {
    require_learn_or_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, DueCardRow>(
        "SELECT s.id AS schedule_id, c.id AS card_id, c.course_id, c.lesson_id,
                c.front, c.back, s.ease, s.interval_days, s.reps, s.lapses, s.due_on
           FROM srs_schedules s
           JOIN micro_cards c ON c.id = s.card_id
          WHERE s.tenant_id = $1 AND s.user_id = $2 AND s.due_on <= CURRENT_DATE
          ORDER BY s.due_on ASC
          LIMIT $3 OFFSET $4",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// POST /v1/learn/srs/review — SM-2 update for one card (quality 0-5).
async fn srs_review(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SrsReviewBody>,
) -> Result<Json<SrsScheduleDto>, ApiError> {
    require_learn_or_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    if !(0..=5).contains(&body.quality) {
        return Err(ApiError::Validation("quality_out_of_range".into()));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_card(&mut tx, tenant, body.card_id).await?.is_none() {
        return Err(ApiError::Validation("card_not_found".into()));
    }

    let prev: Option<(BigDecimal, i32, i32, i32)> = sqlx::query_as(
        "SELECT ease, interval_days, reps, lapses FROM srs_schedules
          WHERE tenant_id = $1 AND user_id = $2 AND card_id = $3",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(body.card_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;

    let mut ease = prev
        .as_ref()
        .map(|(e, _, _, _)| bd_to_f64(e))
        .unwrap_or(2.5);
    let mut interval = prev.as_ref().map(|(_, i, _, _)| *i).unwrap_or(0) as f64;
    let mut reps = prev.as_ref().map(|(_, _, r, _)| *r).unwrap_or(0);
    let mut lapses = prev.as_ref().map(|(_, _, _, l)| *l).unwrap_or(0);

    let quality = body.quality;
    if quality >= 3 {
        reps += 1;
        interval = match reps {
            1 => 1.0,
            2 => 6.0,
            _ => (interval.max(1.0) * ease).round().min(365.0),
        };
    } else {
        reps = 0;
        interval = 1.0;
        lapses += 1;
    }
    ease = (ease + 0.1 - (5 - quality) as f64 * (0.08 + (5 - quality) as f64 * 0.02)).max(1.3);
    ease = (ease * 100.0).round() / 100.0;
    let due_on = chrono::Utc::now().date_naive() + chrono::Duration::days(interval.max(1.0) as i64);

    let row = sqlx::query_as::<_, SrsRow>(
        "INSERT INTO srs_schedules
            (tenant_id, user_id, card_id, ease, interval_days, reps, lapses, due_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id, user_id, card_id) DO UPDATE SET
             ease = EXCLUDED.ease,
             interval_days = EXCLUDED.interval_days,
             reps = EXCLUDED.reps,
             lapses = EXCLUDED.lapses,
             due_on = EXCLUDED.due_on,
             updated_at = now()
         RETURNING id, tenant_id, user_id, card_id, ease, interval_days, reps,
                   lapses, due_on, updated_at",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(body.card_id)
    .bind(f64_to_bd(ease)?)
    .bind(interval as i32)
    .bind(reps)
    .bind(lapses)
    .bind(due_on)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into()))
}

// ===========================================================================
// XP + leaderboard (shared gamification ledger)
// ===========================================================================

const XP_KINDS: &[&str] = &["quiz", "micro", "streak"];
const MAX_XP_PER_EVENT: i32 = 10_000;

#[derive(Debug, Serialize)]
pub struct XpAwardDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub course_id: Option<Uuid>,
    pub kind: String,
    pub points: i64,
    pub meta: Value,
    pub dedup_key: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub awarded: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct XpRow {
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    course_id: Option<Uuid>,
    kind: String,
    points: i32,
    meta: Value,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
pub struct XpBody {
    pub kind: String,
    pub points: i32,
    #[serde(default)]
    pub course_id: Option<Uuid>,
    #[serde(default)]
    pub meta: Option<Value>,
    /// Optional idempotency key (scoped to the tenant + caller internally).
    #[serde(default)]
    pub dedup_key: Option<String>,
}

/// POST /v1/learn/xp — record an XP event. Idempotent per dedup key.
async fn award_xp(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<XpBody>,
) -> Result<Json<XpAwardDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let kind = req_enum(&body.kind, XP_KINDS, "kind")?;
    if !(1..=MAX_XP_PER_EVENT).contains(&body.points) {
        return Err(ApiError::Validation("points_out_of_range".into()));
    }
    let meta = body.meta.clone().unwrap_or_else(|| json!({}));
    let dedup_key = match body
        .dedup_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(k) => {
            if k.chars().count() > 200 {
                return Err(ApiError::Validation("dedup_key_too_long".into()));
            }
            format!("learn:{tenant}:{}:{k}", ctx.user_id)
        }
        None => format!("learn:{tenant}:{}:{}:{}", ctx.user_id, kind, Uuid::new_v4()),
    };

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if let Some(course_id) = body.course_id {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM courses WHERE id = $1 AND tenant_id = $2")
                .bind(course_id)
                .bind(tenant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        if exists.is_none() {
            return Err(ApiError::Validation("course_not_found".into()));
        }
    }

    let inserted: Option<XpRow> = sqlx::query_as::<_, XpRow>(
        "INSERT INTO xp_events (tenant_id, user_id, course_id, kind, points, dedup_key, meta)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (dedup_key) DO NOTHING
         RETURNING id, tenant_id, user_id, course_id, kind, points, meta, created_at",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(body.course_id)
    .bind(&kind)
    .bind(body.points)
    .bind(&dedup_key)
    .bind(&meta)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;

    let (row, awarded) = match inserted {
        Some(r) => (r, true),
        None => {
            // `xp_events.dedup_key` is globally unique, so the tenant/user
            // predicate is what keeps a key claimed by somebody else from
            // being reported back as this caller's award.
            let r: XpRow = sqlx::query_as(
                "SELECT id, tenant_id, user_id, course_id, kind, points, meta, created_at
                   FROM xp_events
                  WHERE dedup_key = $1 AND tenant_id = $2 AND user_id = $3",
            )
            .bind(&dedup_key)
            .bind(tenant)
            .bind(ctx.user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or(ApiError::Conflict("xp_dedup_conflict".into()))?;
            (r, false)
        }
    };
    tx.commit().await.map_err(internal)?;

    Ok(Json(XpAwardDto {
        id: row.id,
        tenant_id: row.tenant_id,
        user_id: row.user_id,
        course_id: row.course_id,
        kind: row.kind,
        points: row.points as i64,
        meta: row.meta,
        dedup_key,
        created_at: row.created_at,
        awarded,
    }))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LeaderboardEntryDto {
    pub user_id: Uuid,
    pub display_name: String,
    pub total_xp: i64,
    pub rank: i64,
}

/// GET /v1/learn/leaderboard — tenant-wide XP standings (opt-outs excluded).
async fn leaderboard(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<LeaderboardEntryDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows: Vec<(Uuid, Option<String>, i64)> = sqlx::query_as(
        "SELECT e.user_id,
                COALESCE(NULLIF(u.display_name, ''), split_part(u.email::text, '@', 1), 'learner')
                    AS display_name,
                SUM(e.points)::BIGINT AS total_xp
           FROM xp_events e
           JOIN users u ON u.id = e.user_id
           LEFT JOIN leaderboard_opt_outs o
             ON o.tenant_id = e.tenant_id AND o.user_id = e.user_id
          WHERE e.tenant_id = $1 AND o.user_id IS NULL
          GROUP BY e.user_id, u.display_name, u.email
          ORDER BY total_xp DESC, e.user_id ASC
          LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .enumerate()
            .map(
                |(i, (user_id, display_name, total_xp))| LeaderboardEntryDto {
                    user_id,
                    display_name: display_name.unwrap_or_else(|| "learner".into()),
                    total_xp,
                    rank: offset + i as i64 + 1,
                },
            )
            .collect(),
    ))
}

// ===========================================================================
// Accessibility alternates
// ===========================================================================

const A11Y_KINDS: &[&str] = &["caption", "alttext", "transcript", "translation"];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct A11yAltDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub file_asset_id: Option<Uuid>,
    pub kind: String,
    pub lang: String,
    pub text: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const A11Y_COLS: &str = "id, tenant_id, file_asset_id, kind, lang, text, status,
    created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateA11yBody {
    pub kind: String,
    #[serde(default)]
    pub file_asset_id: Option<Uuid>,
    #[serde(default)]
    pub lang: Option<String>,
    /// Pre-written text; when omitted, a deterministic stub is generated from
    /// the asset object key (or `source_name`).
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub source_name: Option<String>,
}

#[derive(Deserialize, Default)]
struct A11yListQuery {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

/// File-name stem of an object key: basename, minus the LAST extension, and
/// never empty (a dotfile like `.hidden.png` keeps its whole name).
fn object_stem(object_key: &str) -> String {
    let file = object_key.rsplit('/').next().unwrap_or(object_key);
    let stem = match file.rsplit_once('.') {
        Some((stem, _)) if !stem.trim().is_empty() => stem,
        _ => file,
    };
    stem.trim().to_string()
}

/// Deterministic a11y stub from the asset file name.
fn a11y_stub(kind: &str, stem: &str, lang: &str, text: Option<&str>) -> Option<String> {
    match kind {
        "alttext" => Some(format!("Image: {stem}")),
        "caption" => Some(format!("Auto captions for {stem}")),
        "transcript" => Some(format!("Transcript of {stem}")),
        "translation" => text.map(|t| format!("[{lang}] {}", t.to_uppercase())),
        _ => None,
    }
}

/// POST /v1/learn/a11y — create a draft caption/alt-text/transcript/translation.
async fn create_a11y_alt(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateA11yBody>,
) -> Result<Json<A11yAltDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let kind = req_enum(&body.kind, A11Y_KINDS, "kind")?;
    let lang = req_lang(body.lang.as_deref())?;
    let provided = opt_text(body.text.as_deref(), 20_000)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let mut file_asset_id = body.file_asset_id;
    let mut stem = body
        .source_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(object_stem);
    if let Some(asset_id) = file_asset_id {
        let row: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, object_key FROM file_assets WHERE id = $1 AND tenant_id = $2",
        )
        .bind(asset_id)
        .bind(tenant)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some((id, object_key)) = row else {
            return Err(ApiError::Validation("file_asset_not_found".into()));
        };
        file_asset_id = Some(id);
        if stem.is_none() {
            stem = Some(object_stem(&object_key));
        }
    }

    let text = match provided {
        Some(t) => t,
        None => {
            let stem = stem.as_deref().filter(|v| !v.is_empty()).unwrap_or("asset");
            a11y_stub(&kind, stem, &lang, body.text.as_deref())
                .ok_or(ApiError::Validation("text_required".into()))?
        }
    };

    let row = sqlx::query_as::<_, A11yAltDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO a11y_alts (tenant_id, file_asset_id, kind, lang, text, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {A11Y_COLS}"
    )))
    .bind(tenant)
    .bind(file_asset_id)
    .bind(&kind)
    .bind(&lang)
    .bind(&text)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

/// GET /v1/learn/a11y — list alternates (optional kind filter).
async fn list_a11y_alts(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<A11yListQuery>,
) -> Result<Json<Vec<A11yAltDto>>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let kind = match q.kind.as_deref() {
        None | Some("") => None,
        Some(v) => Some(req_enum(v, A11Y_KINDS, "kind")?),
    };
    let (limit, offset) = page_of(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, A11yAltDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {A11Y_COLS} FROM a11y_alts
          WHERE tenant_id = $1 AND ($2::text IS NULL OR kind = $2)
          ORDER BY created_at DESC
          LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

/// POST /v1/learn/a11y/{id}/approve — draft -> approved (idempotent).
async fn approve_a11y_alt(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<A11yAltDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, A11yAltDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE a11y_alts SET status = 'approved', updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status <> 'approved'
         RETURNING {A11Y_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let row = match row {
        Some(r) => r,
        None => sqlx::query_as::<_, A11yAltDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {A11Y_COLS} FROM a11y_alts WHERE id = $1 AND tenant_id = $2"
        )))
        .bind(id)
        .bind(tenant)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or(ApiError::NotFound)?,
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ===========================================================================
// Translation cache (deterministic read-through stub)
// ===========================================================================

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TranslationDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub source_kind: String,
    pub source_id: Uuid,
    pub source_version: i32,
    pub target_lang: String,
    pub text: String,
    pub verified: bool,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct TranslationReadDto {
    #[serde(flatten)]
    pub entry: TranslationDto,
    pub cache_hit: bool,
    /// True when a teacher-verified row was kept even though it was
    /// translated from an older `source_version` than the one requested.
    pub stale: bool,
}

const TRANSLATION_COLS: &str = "id, tenant_id, source_kind, source_id, source_version,
    target_lang, text, verified, updated_at";

#[derive(Deserialize)]
pub struct TranslationQuery {
    pub source_kind: String,
    pub source_id: Uuid,
    pub target_lang: String,
    #[serde(default)]
    pub source_version: Option<i32>,
    /// Required only on a cache miss (the stub translates it deterministically).
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Deserialize)]
pub struct UpsertTranslationBody {
    pub source_kind: String,
    pub source_id: Uuid,
    pub target_lang: String,
    #[serde(default = "default_source_version")]
    pub source_version: i32,
    pub text: String,
    #[serde(default)]
    pub verified: bool,
}

fn default_source_version() -> i32 {
    1
}

async fn fetch_translation(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    source_kind: &str,
    source_id: Uuid,
    target_lang: &str,
) -> Result<Option<TranslationDto>, ApiError> {
    sqlx::query_as::<_, TranslationDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {TRANSLATION_COLS} FROM translation_cache
          WHERE tenant_id = $1 AND source_kind = $2 AND source_id = $3
            AND target_lang = $4"
    )))
    .bind(tenant)
    .bind(source_kind)
    .bind(source_id)
    .bind(target_lang)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// GET /v1/learn/translations — read-through cache: a hit for the requested
/// `source_version` (or newer) returns the cached row (`cache_hit: true`); a
/// miss — including a row translated from an older source revision —
/// regenerates the deterministic stub and persists it with `verified: false`.
/// A teacher-verified row is never regenerated; it comes back flagged
/// `stale: true` instead so the UI can ask for a re-translation.
async fn get_translation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<TranslationQuery>,
) -> Result<Json<TranslationReadDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let source_kind = req_text(&q.source_kind, "source_kind", 64)?;
    let target_lang = req_lang(Some(&q.target_lang))?;
    let source_version = q.source_version.unwrap_or(1).max(1);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if let Some(hit) =
        fetch_translation(&mut tx, tenant, &source_kind, q.source_id, &target_lang).await?
    {
        let stale = hit.source_version < source_version;
        let has_source_text = !q.text.as_deref().unwrap_or("").trim().is_empty();
        // Regenerate only a stale, unverified row, and only when the caller
        // supplied the source text the stub needs; otherwise serve the cached
        // row (flagged `stale`) instead of newly failing with `text_required`.
        if !stale || hit.verified || !has_source_text {
            tx.commit().await.map_err(internal)?;
            return Ok(Json(TranslationReadDto {
                entry: hit,
                cache_hit: true,
                stale,
            }));
        }
    }

    let text =
        opt_text(q.text.as_deref(), 20_000)?.ok_or(ApiError::Validation("text_required".into()))?;
    let stub = format!("[{target_lang}:v{source_version}] {}", text.to_uppercase());

    let row = sqlx::query_as::<_, TranslationDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO translation_cache
            (tenant_id, source_kind, source_id, source_version, target_lang, text, verified)
         VALUES ($1, $2, $3, $4, $5, $6, FALSE)
         ON CONFLICT (tenant_id, source_kind, source_id, target_lang) DO UPDATE SET
             source_version = EXCLUDED.source_version,
             text = EXCLUDED.text,
             verified = FALSE,
             updated_at = now()
         RETURNING {TRANSLATION_COLS}"
    )))
    .bind(tenant)
    .bind(&source_kind)
    .bind(q.source_id)
    .bind(source_version)
    .bind(&target_lang)
    .bind(&stub)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(TranslationReadDto {
        entry: row,
        cache_hit: false,
        stale: false,
    }))
}

/// POST /v1/learn/translations — teacher-provided (or corrected) translation.
async fn put_translation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<UpsertTranslationBody>,
) -> Result<Json<TranslationDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let source_kind = req_text(&body.source_kind, "source_kind", 64)?;
    let target_lang = req_lang(Some(&body.target_lang))?;
    let text = req_text(&body.text, "text", 20_000)?;
    if body.source_version < 1 {
        return Err(ApiError::Validation("source_version_invalid".into()));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, TranslationDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO translation_cache
            (tenant_id, source_kind, source_id, source_version, target_lang, text, verified)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, source_kind, source_id, target_lang) DO UPDATE SET
             source_version = EXCLUDED.source_version,
             text = EXCLUDED.text,
             verified = EXCLUDED.verified,
             updated_at = now()
         RETURNING {TRANSLATION_COLS}"
    )))
    .bind(tenant)
    .bind(&source_kind)
    .bind(body.source_id)
    .bind(body.source_version)
    .bind(&target_lang)
    .bind(&text)
    .bind(body.verified)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        // Rubric feedback drafts (Teach/Grade)
        .route(
            "/v1/learn/feedback/draft",
            routing::post(create_feedback_draft),
        )
        .route("/v1/learn/feedback/{id}", routing::get(get_feedback_draft))
        .route(
            "/v1/learn/feedback/{id}/approve",
            routing::post(approve_feedback_draft),
        )
        .route(
            "/v1/learn/feedback/{id}/send",
            routing::post(send_feedback_draft),
        )
        // Adaptive paths (Learn own + Teach all)
        .route(
            "/v1/learn/adaptive",
            routing::get(get_adaptive).post(post_adaptive),
        )
        // At-risk signals (MembersManage/OrgManage)
        .route("/v1/learn/at-risk", routing::get(list_at_risk))
        .route(
            "/v1/learn/at-risk/recompute",
            routing::post(recompute_at_risk),
        )
        // Skill taxonomy (Teach)
        .route(
            "/v1/learn/skills",
            routing::post(create_skill).get(list_skills),
        )
        .route(
            "/v1/learn/skills/{id}",
            routing::get(get_skill)
                .patch(patch_skill)
                .delete(delete_skill),
        )
        .route("/v1/learn/tag", routing::post(tag_content))
        // Micro cards + SRS (Learn)
        .route(
            "/v1/learn/micro-cards",
            routing::post(create_micro_card).get(list_micro_cards),
        )
        .route(
            "/v1/learn/micro-cards/{id}",
            routing::get(get_micro_card)
                .patch(patch_micro_card)
                .delete(delete_micro_card),
        )
        .route("/v1/learn/srs/due", routing::get(srs_due))
        .route("/v1/learn/srs/review", routing::post(srs_review))
        // XP + leaderboard (any member)
        .route("/v1/learn/xp", routing::post(award_xp))
        .route("/v1/learn/leaderboard", routing::get(leaderboard))
        // Accessibility alternates (Teach)
        .route(
            "/v1/learn/a11y",
            routing::post(create_a11y_alt).get(list_a11y_alts),
        )
        .route(
            "/v1/learn/a11y/{id}/approve",
            routing::post(approve_a11y_alt),
        )
        // Translations (Teach)
        .route(
            "/v1/learn/translations",
            routing::get(get_translation).post(put_translation),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_stem_strips_only_the_last_extension() {
        assert_eq!(object_stem("clips/physics.ch1.mp4"), "physics.ch1");
        assert_eq!(object_stem("notes.txt"), "notes");
        assert_eq!(object_stem("lectures/no-extension"), "no-extension");
    }

    #[test]
    fn object_stem_never_returns_an_empty_stem() {
        assert_eq!(object_stem(".hidden.png"), ".hidden");
        assert_eq!(object_stem("uploads/.env"), ".env");
    }

    #[test]
    fn a11y_stub_builds_alt_text_from_the_stem() {
        let alt = a11y_stub("alttext", "diagram", "en", None);
        assert_eq!(alt.as_deref(), Some("Image: diagram"));
        let caption = a11y_stub("caption", "lecture-1", "en", None);
        assert_eq!(caption.as_deref(), Some("Auto captions for lecture-1"));
    }

    #[test]
    fn a11y_stub_translation_needs_source_text() {
        let hit = a11y_stub("translation", "x", "fr", Some("hello"));
        assert_eq!(hit.as_deref(), Some("[fr] HELLO"));
        assert!(a11y_stub("translation", "x", "fr", None).is_none());
        assert!(a11y_stub("mystery", "x", "en", None).is_none());
    }

    #[test]
    fn risk_level_uses_the_documented_thresholds() {
        assert_eq!(risk_level(0.0), "none");
        assert_eq!(risk_level(24.9), "none");
        assert_eq!(risk_level(25.0), "watch");
        assert_eq!(risk_level(50.0), "support");
        assert_eq!(risk_level(75.0), "urgent");
        assert_eq!(risk_level(100.0), "urgent");
    }

    #[test]
    fn stub_feedback_splits_strengths_from_gaps() {
        let rubric = json!({
            "criteria": [
                { "name": "clarity", "score": 9.0, "max": 10.0 },
                { "name": "evidence", "score": 4.0, "max": 10.0 },
                { "name": "style", "score": 6.0, "max": 10.0 }
            ]
        });
        let (summary, strengths, gaps, next, confidence) = stub_feedback(&rubric);
        assert_eq!(strengths.as_array().map(|a| a.len()), Some(1));
        assert_eq!(gaps.as_array().map(|a| a.len()), Some(1));
        assert_eq!(next.as_array().map(|a| a.len()), Some(1));
        assert!(summary.contains("3 rubric criteria"), "got {summary}");
        assert!((confidence - 35.0).abs() < 1e-9);
    }
}
