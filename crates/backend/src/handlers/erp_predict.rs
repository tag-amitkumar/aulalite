// crates/backend/src/handlers/erp_predict.rs
//
// Phase E: predictive scoring (admission-funnel enrolment, student dropout
// risk, fee promise-to-pay), grievance triage routing, and a stubbed OCR
// intake pipeline. Everything here is DETERMINISTIC: the "models" are logistic
// / rules STUBS computed as pure functions of the tenant's own rows — no
// network calls, no RNG — and every write is an idempotent UPSERT keyed by
// (tenant_id, entity_id), so re-running a recompute twice yields identical
// scores (only computed_at moves).
//
// Auth shape mirrors `handlers::erp_foundation` / `handlers::erp_comms`:
// every handler extracts `Extension<RequestContext>` (built by the auth
// middleware) and scopes all reads/writes to `ctx.tenant_id` inside a
// `db::begin_with_context` tx, so the FORCE RLS `tenant_isolation` policies
// apply under `aulalite_app`. Defence-in-depth: SQL also filters tenant_id
// explicitly. All endpoints are staff-gated (OrganizationManage OR
// MembersManage) — these are back-office prediction/ops consoles.
//
// Routes:
//   * POST /v1/predict/enrol/recompute     (logistic stub over lead touches)
//   * GET  /v1/predict/enrol               (?band=rare|low|med|high)
//   * POST /v1/predict/dropout/recompute   (rules stub: attendance<75, missed
//                                           assignments, overdue invoices)
//   * GET  /v1/predict/dropout             (?min_risk=0..1)
//   * POST /v1/predict/ptp/recompute       (rules stub over paid-late history)
//   * GET  /v1/predict/ptp                 (?segment=polite|standard|human)
//   * POST /v1/triage/classify             ({grievance_id} OR {text}) ->
//                                          keyword classifier + queue row
//   * GET  /v1/triage/queue                (?status & ?urgency)
//   * POST /v1/triage/{id}/assign          ({assignee, status?})
//   * GET  /v1/ocr/jobs                    (?status)
//   * POST /v1/ocr/jobs                    ({file_key, vault_doc_id?, form?})
//   * POST /v1/ocr/jobs/{id}/review        ({action: approve|reject})
//   * GET  /v1/ocr/duplicates              (fingerprint groups, occurrences>1)
//
// WIRING (returned as a snippet, NOT applied — mod.rs / lib.rs are untouched):
//   // crates/backend/src/handlers/mod.rs
//   pub mod erp_predict;
//   // crates/backend/src/lib.rs, inside the authed router builder:
//   .merge(handlers::erp_predict::routes())
//
// Uses ONLY runtime sqlx (`sqlx::AssertSqlSafe` — there is no DATABASE_URL at
// build). NUMERIC columns use sqlx::types::BigDecimal; jsonb uses
// serde_json::Value; DATE uses chrono::NaiveDate.

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::BigDecimal;
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/predict/enrol/recompute",
            routing::post(enrol_recompute),
        )
        .route("/v1/predict/enrol", routing::get(enrol_list))
        .route(
            "/v1/predict/dropout/recompute",
            routing::post(dropout_recompute),
        )
        .route("/v1/predict/dropout", routing::get(dropout_list))
        .route("/v1/predict/ptp/recompute", routing::post(ptp_recompute))
        .route("/v1/predict/ptp", routing::get(ptp_list))
        .route("/v1/triage/classify", routing::post(triage_classify))
        .route("/v1/triage/queue", routing::get(triage_queue_list))
        .route("/v1/triage/{id}/assign", routing::post(triage_assign))
        .route("/v1/ocr/jobs", routing::get(ocr_list).post(ocr_create))
        .route("/v1/ocr/jobs/{id}/review", routing::post(ocr_review))
        .route("/v1/ocr/duplicates", routing::get(ocr_duplicates_list))
}

// ---------------------------------------------------------------------------
// Auth + shared helpers
// ---------------------------------------------------------------------------

/// Phase E gate: OrganizationManage OR MembersManage (back-office consoles).
fn require_predict_staff(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    if !(ctx.can_manage_organization() || ctx.can_manage_members()) {
        return Err(ApiError::Forbidden);
    }
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

/// FK-less writes can only violate the users(id) reference (23503); map that
/// to a stable 422 like `handlers::erp_foundation`. A unique violation (23505)
/// means a concurrent request already created the row and is a 409, not a 500.
fn integrity_err(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            Some("23505") => return ApiError::Conflict("already_exists".into()),
            _ => {}
        }
    }
    internal(e)
}

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 100;
/// Rows fetched per keyset page inside a recompute. The handlers page through
/// the whole tenant with `id > <last id of the previous page>`, so this is a
/// batch size, not a cap on how many rows get scored.
const MAX_RECOMPUTE: i64 = 500;
const TOP_RISKS: i64 = 10;

#[derive(Deserialize, Default)]
pub struct PageQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

fn clamp_limit(v: Option<i64>) -> i64 {
    v.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

fn clamp_offset(v: Option<i64>) -> i64 {
    v.unwrap_or(0).max(0)
}

fn opt_enum(v: Option<String>, field: &str, allowed: &[&str]) -> Result<Option<String>, ApiError> {
    match v {
        None => Ok(None),
        Some(s) if allowed.contains(&s.as_str()) => Ok(Some(s)),
        Some(_) => Err(ApiError::Validation(format!("{field}_invalid"))),
    }
}

fn decimal4(v: f64) -> BigDecimal {
    BigDecimal::from_str(&format!("{:.4}", v.clamp(0.0, 1.0)))
        .unwrap_or_else(|_| BigDecimal::from(0))
}

fn decimal3(v: f64) -> BigDecimal {
    BigDecimal::from_str(&format!("{:.3}", v.clamp(0.0, 1.0)))
        .unwrap_or_else(|_| BigDecimal::from(0))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------------
// Predict: enrol (admission funnel) — logistic stub over lead touches
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EnrolScoreDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub lead_id: Uuid,
    pub p_enrol: BigDecimal,
    pub band: String,
    pub drivers: Value,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const ENROL_COLS: &str = "e.id, e.tenant_id, e.lead_id, e.p_enrol, e.band, e.drivers,
       e.computed_at, e.created_at, e.updated_at";

/// One feature row per open lead: touch count + recency (days).
#[derive(Debug, sqlx::FromRow)]
struct LeadFeatureRow {
    lead_id: Uuid,
    source: String,
    stage: String,
    touches: i64,
    days_since_touch: i64,
}

const ENROL_FEATURES_SQL: &str = "
  SELECT l.id AS lead_id,
         l.source AS source,
         l.stage AS stage,
         COALESCE(COUNT(f.id), 0)::bigint AS touches,
         COALESCE(
             EXTRACT(EPOCH FROM (now() - COALESCE(MAX(f.created_at), l.created_at)))
                 / 86400.0,
             0
         )::bigint AS days_since_touch
    FROM admission_leads l
    LEFT JOIN lead_followups f
      ON f.tenant_id = l.tenant_id AND f.lead_id = l.id
   WHERE l.tenant_id = $1
     AND l.stage IN ('new', 'contacted', 'counselled', 'applied', 'offered')
     AND l.id > $3
   GROUP BY l.id
   ORDER BY l.id
   LIMIT $2";

const ENROL_UPSERT_SQL: &str = "
INSERT INTO enrol_scores (tenant_id, lead_id, p_enrol, band, drivers, computed_at)
VALUES ($1, $2, $3, $4, $5, now())
ON CONFLICT (tenant_id, lead_id) DO UPDATE
   SET p_enrol = EXCLUDED.p_enrol,
       band = EXCLUDED.band,
       drivers = EXCLUDED.drivers,
       computed_at = now(),
       updated_at = now()";

/// Logistic-stub scoring: z = -1.2 + 0.35*touches - 0.08*days + source/stage
/// bonuses; p = sigmoid(z); band by p (high >= .75, med >= .5, low >= .25,
/// else rare). Pure function of the feature row — deterministic.
fn enrol_score(l: &LeadFeatureRow) -> (BigDecimal, &'static str, Value) {
    let days = l.days_since_touch.clamp(0, 60) as f64;
    let touches = l.touches.clamp(0, 20) as f64;
    let source_bonus: f64 = match l.source.as_str() {
        "referral" => 0.8,
        "walkin" => 0.4,
        "website" => 0.1,
        _ => -0.3, // ads
    };
    let stage_bonus: f64 = match l.stage.as_str() {
        "applied" => 1.5,
        "offered" => 1.2,
        "counselled" => 0.6,
        "contacted" => 0.2,
        _ => 0.0, // new
    };
    let z = -1.2 + 0.35 * touches - 0.08 * days + source_bonus + stage_bonus;
    let p = 1.0 / (1.0 + (-z).exp());
    let band: &'static str = if p >= 0.75 {
        "high"
    } else if p >= 0.5 {
        "med"
    } else if p >= 0.25 {
        "low"
    } else {
        "rare"
    };
    let drivers = json!({
        "model": "logistic-stub-v1",
        "touches": l.touches,
        "days_since_touch": l.days_since_touch,
        "source": l.source,
        "stage": l.stage,
        "link_z": round3(z),
        "signals": {
            "touch_bonus": round3(0.35 * touches),
            "recency_penalty": round3(-0.08 * days),
            "source_bonus": source_bonus,
            "stage_bonus": stage_bonus,
        },
    });
    (decimal4(p), band, drivers)
}

#[derive(Serialize)]
pub struct EnrolRecomputeDto {
    pub recomputed: i64,
    pub top_risks: Vec<EnrolScoreDto>,
}

async fn enrol_recompute(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<EnrolRecomputeDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    // Keyset paging over the whole open pipeline: every page picks up where
    // the previous one stopped, so tenants with more than MAX_RECOMPUTE leads
    // are fully scored instead of silently truncated to the lowest ids.
    let mut recomputed: i64 = 0;
    let mut cursor = Uuid::nil();
    loop {
        let page_sql = sqlx::AssertSqlSafe(ENROL_FEATURES_SQL.to_string());
        let leads = sqlx::query_as::<_, LeadFeatureRow>(page_sql)
            .bind(tenant)
            .bind(MAX_RECOMPUTE)
            .bind(cursor)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
        let fetched = leads.len() as i64;
        for l in &leads {
            let (p, band, drivers) = enrol_score(l);
            sqlx::query(sqlx::AssertSqlSafe(ENROL_UPSERT_SQL.to_string()))
                .bind(tenant)
                .bind(l.lead_id)
                .bind(p)
                .bind(band)
                .bind(drivers)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            recomputed += 1;
        }
        match leads.last() {
            Some(last) if fetched >= MAX_RECOMPUTE => cursor = last.lead_id,
            _ => break,
        }
    }

    // "Top risks" = open pipeline leads LEAST likely to enrol (p ascending).
    // Joined back to the live pipeline so a lead that has since been won or
    // lost cannot keep a stale (and, ordered ascending, top-ranked) score.
    let top_risks = sqlx::query_as::<_, EnrolScoreDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {ENROL_COLS}
           FROM enrol_scores e
           JOIN admission_leads l
             ON l.tenant_id = e.tenant_id AND l.id = e.lead_id
            AND l.stage IN ('new', 'contacted', 'counselled', 'applied', 'offered')
          WHERE e.tenant_id = $1
          ORDER BY e.p_enrol ASC, e.lead_id ASC
          LIMIT {TOP_RISKS}"
    )))
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;
    Ok(Json(EnrolRecomputeDto {
        recomputed,
        top_risks,
    }))
}

#[derive(Deserialize)]
pub struct EnrolListQuery {
    #[serde(flatten)]
    pub page: PageQuery,
    pub band: Option<String>,
}

async fn enrol_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<EnrolListQuery>,
) -> Result<Json<Vec<EnrolScoreDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let band = opt_enum(q.band, "band", &["rare", "low", "med", "high"])?;
    let (limit, offset) = (clamp_limit(q.page.limit), clamp_offset(q.page.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, EnrolScoreDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {ENROL_COLS}
           FROM enrol_scores e
           JOIN admission_leads l
             ON l.tenant_id = e.tenant_id AND l.id = e.lead_id
            AND l.stage IN ('new', 'contacted', 'counselled', 'applied', 'offered')
          WHERE e.tenant_id = $1
            AND ($2::text IS NULL OR e.band = $2)
          ORDER BY e.p_enrol ASC, e.lead_id ASC
          LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(band)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Predict: dropout risk — deterministic rules stub
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DropoutScoreDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_profile_id: Uuid,
    pub risk: BigDecimal,
    pub drivers: Value,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const DROPOUT_COLS: &str = "d.id, d.tenant_id, d.student_profile_id, d.risk, d.drivers,
       d.computed_at, d.created_at, d.updated_at";

/// One aggregate row per active student:
///   attended/total — live-session attendance
///   missed         — published assignments past due with no submission
///   overdue        — issued/partial/overdue invoices past their due date
#[derive(Debug, sqlx::FromRow)]
struct StudentFeatureRow {
    student_profile_id: Uuid,
    attended: i64,
    total_sessions: i64,
    missed_assignments: i64,
    overdue_invoices: i64,
}

const DROPOUT_FEATURES_SQL: &str = "
  SELECT sp.id AS student_profile_id,
         COALESCE(att.attended, 0)::bigint AS attended,
         COALESCE(att.total_sessions, 0)::bigint AS total_sessions,
         COALESCE(msd.missed, 0)::bigint AS missed_assignments,
         COALESCE(inv.overdue, 0)::bigint AS overdue_invoices
    FROM student_profiles sp
    LEFT JOIN LATERAL (
        -- Numerator and denominator must describe the SAME population: the
        -- ended sessions of the courses this student is actively enrolled in.
        SELECT COUNT(*) FILTER (WHERE a.session_id IS NOT NULL)::bigint AS attended,
               COUNT(*)::bigint AS total_sessions
          FROM live_sessions ls
          LEFT JOIN attendance a
            ON a.tenant_id = ls.tenant_id AND a.session_id = ls.id
           AND a.user_id = sp.user_id
         WHERE ls.tenant_id = sp.tenant_id
           AND ls.status = 'ended'
           AND ls.actual_started_at IS NOT NULL
           AND EXISTS (SELECT 1 FROM course_memberships cm
                        WHERE cm.tenant_id = sp.tenant_id
                          AND cm.user_id = sp.user_id
                          AND cm.course_id = ls.course_id
                          AND cm.status = 'active')
    ) att ON TRUE
    LEFT JOIN LATERAL (
        SELECT COUNT(*)::bigint AS missed
          FROM assignments a
         WHERE a.tenant_id = sp.tenant_id
           AND a.status = 'published'
           AND a.due_at IS NOT NULL AND a.due_at < now()
           AND EXISTS (SELECT 1 FROM course_memberships cm
                        WHERE cm.tenant_id = sp.tenant_id
                          AND cm.user_id = sp.user_id
                          AND cm.course_id = a.course_id
                          AND cm.status = 'active')
           AND NOT EXISTS (SELECT 1 FROM submissions sub
                            WHERE sub.assignment_id = a.id
                              AND sub.student_user_id = sp.user_id
                              AND sub.status <> 'draft')
    ) msd ON TRUE
    LEFT JOIN LATERAL (
        SELECT COUNT(*)::bigint AS overdue
          FROM invoices i
         WHERE i.tenant_id = sp.tenant_id
           AND i.student_profile_id = sp.id
           AND (i.status = 'overdue'
                OR (i.status IN ('issued', 'partial') AND i.due_on < CURRENT_DATE))
    ) inv ON TRUE
   WHERE sp.tenant_id = $1 AND sp.status = 'active'
     AND sp.id > $3
   ORDER BY sp.id
   LIMIT $2";

const DROPOUT_UPSERT_SQL: &str = "
INSERT INTO dropout_scores (tenant_id, student_profile_id, risk, drivers, computed_at)
VALUES ($1, $2, $3, $4, now())
ON CONFLICT (tenant_id, student_profile_id) DO UPDATE
   SET risk = EXCLUDED.risk,
       drivers = EXCLUDED.drivers,
       computed_at = now(),
       updated_at = now()";

/// Rules stub (max 6 points -> risk = points / 6, capped at 1):
///   * attendance < 75%            -> +2
///   * missed assignments (cap 2)  -> +1 each
///   * overdue invoices (cap 2)    -> +1 each
fn dropout_score(r: &StudentFeatureRow) -> (BigDecimal, Value) {
    let total = r.total_sessions.max(0);
    let attended = r.attended.clamp(0, total);
    let att_pct = if total == 0 {
        100.0
    } else {
        attended as f64 * 100.0 / total as f64
    };
    let mut points: f64 = 0.0;
    let mut signals: Vec<&str> = Vec::new();
    if att_pct < 75.0 {
        points += 2.0;
        signals.push("attendance_below_75");
    }
    if r.missed_assignments > 0 {
        points += r.missed_assignments.min(2) as f64;
        signals.push("missed_assignments");
    }
    if r.overdue_invoices > 0 {
        points += r.overdue_invoices.min(2) as f64;
        signals.push("overdue_invoices");
    }
    let risk = (points / 6.0).clamp(0.0, 1.0);
    let drivers = json!({
        "model": "rules-stub-v1",
        "attendance_pct": round3(att_pct),
        "attended": attended,
        "total_sessions": total,
        "missed_assignments": r.missed_assignments,
        "overdue_invoices": r.overdue_invoices,
        "points": points,
        "max_points": 6.0,
        "signals": signals,
    });
    (decimal3(risk), drivers)
}

#[derive(Serialize)]
pub struct DropoutRecomputeDto {
    pub recomputed: i64,
    pub top_risks: Vec<DropoutScoreDto>,
}

async fn dropout_recompute(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<DropoutRecomputeDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    // Keyset paging (see `enrol_recompute`): score every active student, not
    // just the MAX_RECOMPUTE lowest profile ids.
    let mut recomputed: i64 = 0;
    let mut cursor = Uuid::nil();
    loop {
        let page_sql = sqlx::AssertSqlSafe(DROPOUT_FEATURES_SQL.to_string());
        let students = sqlx::query_as::<_, StudentFeatureRow>(page_sql)
            .bind(tenant)
            .bind(MAX_RECOMPUTE)
            .bind(cursor)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
        let fetched = students.len() as i64;
        for r in &students {
            let (risk, drivers) = dropout_score(r);
            sqlx::query(sqlx::AssertSqlSafe(DROPOUT_UPSERT_SQL.to_string()))
                .bind(tenant)
                .bind(r.student_profile_id)
                .bind(risk)
                .bind(drivers)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            recomputed += 1;
        }
        match students.last() {
            Some(last) if fetched >= MAX_RECOMPUTE => cursor = last.student_profile_id,
            _ => break,
        }
    }

    // Joined back to the live roster so an exited student cannot keep a stale
    // (and, ordered by risk DESC, top-ranked) score.
    let top_risks = sqlx::query_as::<_, DropoutScoreDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DROPOUT_COLS}
           FROM dropout_scores d
           JOIN student_profiles sp
             ON sp.tenant_id = d.tenant_id AND sp.id = d.student_profile_id
            AND sp.status = 'active'
          WHERE d.tenant_id = $1
          ORDER BY d.risk DESC, d.student_profile_id ASC
          LIMIT {TOP_RISKS}"
    )))
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;
    Ok(Json(DropoutRecomputeDto {
        recomputed,
        top_risks,
    }))
}

#[derive(Deserialize)]
pub struct DropoutListQuery {
    #[serde(flatten)]
    pub page: PageQuery,
    pub min_risk: Option<f64>,
}

async fn dropout_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<DropoutListQuery>,
) -> Result<Json<Vec<DropoutScoreDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let min_risk = match q.min_risk {
        None => None,
        Some(v) if (0.0..=1.0).contains(&v) => Some(decimal3(v)),
        Some(_) => return Err(ApiError::Validation("min_risk_out_of_range".into())),
    };
    let (limit, offset) = (clamp_limit(q.page.limit), clamp_offset(q.page.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, DropoutScoreDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DROPOUT_COLS}
           FROM dropout_scores d
           JOIN student_profiles sp
             ON sp.tenant_id = d.tenant_id AND sp.id = d.student_profile_id
            AND sp.status = 'active'
          WHERE d.tenant_id = $1
            AND ($2::numeric IS NULL OR d.risk >= $2)
          ORDER BY d.risk DESC, d.student_profile_id ASC
          LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(min_risk)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Predict: fee promise-to-pay — deterministic rules stub over paid-late history
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct FeePtpDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_profile_id: Uuid,
    pub ptp: BigDecimal,
    pub segment: String,
    pub drivers: Value,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const PTP_COLS: &str = "f.id, f.tenant_id, f.student_profile_id, f.ptp, f.segment, f.drivers,
       f.computed_at, f.created_at, f.updated_at";

#[derive(Debug, sqlx::FromRow)]
struct PtpFeatureRow {
    student_profile_id: Uuid,
    paid_late: i64,
    paid_ontime: i64,
    overdue_now: i64,
}

/// Paid-late proxy: a `paid` invoice counts as late when its last update
/// (payment recording) landed after its due date.
const PTP_FEATURES_SQL: &str = "
  SELECT i.student_profile_id AS student_profile_id,
         COUNT(*) FILTER (WHERE i.status = 'paid' AND i.due_on IS NOT NULL
                           AND i.updated_at::date > i.due_on)::bigint AS paid_late,
         COUNT(*) FILTER (WHERE i.status = 'paid'
                           AND (i.due_on IS NULL OR i.updated_at::date <= i.due_on))::bigint
             AS paid_ontime,
         COUNT(*) FILTER (WHERE i.status = 'overdue'
                           OR (i.status IN ('issued', 'partial')
                               AND i.due_on < CURRENT_DATE))::bigint AS overdue_now
    FROM invoices i
   WHERE i.tenant_id = $1
     AND i.status IN ('issued', 'partial', 'paid', 'overdue')
     AND i.student_profile_id > $3
   GROUP BY i.student_profile_id
   ORDER BY i.student_profile_id
   LIMIT $2";

const PTP_UPSERT_SQL: &str = "
INSERT INTO fee_ptp (tenant_id, student_profile_id, ptp, segment, drivers, computed_at)
VALUES ($1, $2, $3, $4, $5, now())
ON CONFLICT (tenant_id, student_profile_id) DO UPDATE
   SET ptp = EXCLUDED.ptp,
       segment = EXCLUDED.segment,
       drivers = EXCLUDED.drivers,
       computed_at = now(),
       updated_at = now()";

/// ptp = ontime / (ontime + late) over payment history (default 0.5 with no
/// history), minus 0.05 per currently-overdue invoice (cap 4).
/// Segment: >= 0.75 polite, >= 0.4 standard, else human.
fn ptp_score(r: &PtpFeatureRow) -> (BigDecimal, &'static str, Value) {
    let history = r.paid_ontime + r.paid_late;
    let raw = if history == 0 {
        0.5
    } else {
        r.paid_ontime as f64 / history as f64
    };
    let penalty = 0.05 * r.overdue_now.clamp(0, 4) as f64;
    let p = (raw - penalty).clamp(0.0, 1.0);
    let segment: &'static str = if p >= 0.75 {
        "polite"
    } else if p >= 0.4 {
        "standard"
    } else {
        "human"
    };
    let mut signals: Vec<&str> = Vec::new();
    if history == 0 {
        signals.push("no_payment_history_default_0_5");
    }
    if r.paid_late > 0 {
        signals.push("paid_late_history");
    }
    if r.overdue_now > 0 {
        signals.push("open_overdue_invoices");
    }
    let drivers = json!({
        "model": "rules-stub-v1",
        "paid_ontime": r.paid_ontime,
        "paid_late": r.paid_late,
        "overdue_now": r.overdue_now,
        "overdue_penalty": round3(-penalty),
        "signals": signals,
    });
    (decimal3(p), segment, drivers)
}

#[derive(Serialize)]
pub struct PtpRecomputeDto {
    pub recomputed: i64,
    pub top_risks: Vec<FeePtpDto>,
}

async fn ptp_recompute(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<PtpRecomputeDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    // Keyset paging (see `enrol_recompute`): score every payer, not just the
    // MAX_RECOMPUTE lowest profile ids.
    let mut recomputed: i64 = 0;
    let mut cursor = Uuid::nil();
    loop {
        let page_sql = sqlx::AssertSqlSafe(PTP_FEATURES_SQL.to_string());
        let rows_in = sqlx::query_as::<_, PtpFeatureRow>(page_sql)
            .bind(tenant)
            .bind(MAX_RECOMPUTE)
            .bind(cursor)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
        let fetched = rows_in.len() as i64;
        for r in &rows_in {
            let (ptp, segment, drivers) = ptp_score(r);
            sqlx::query(sqlx::AssertSqlSafe(PTP_UPSERT_SQL.to_string()))
                .bind(tenant)
                .bind(r.student_profile_id)
                .bind(ptp)
                .bind(segment)
                .bind(drivers)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            recomputed += 1;
        }
        match rows_in.last() {
            Some(last) if fetched >= MAX_RECOMPUTE => cursor = last.student_profile_id,
            _ => break,
        }
    }

    // "Top risks" = payers LEAST likely to pay on time (ptp ascending).
    // Restricted to profiles that still have invoices in the scored statuses,
    // so a pruned payer cannot keep a stale (top-ranked) low ptp.
    let top_risks = sqlx::query_as::<_, FeePtpDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {PTP_COLS}
           FROM fee_ptp f
          WHERE f.tenant_id = $1
            AND EXISTS (SELECT 1 FROM invoices i
                         WHERE i.tenant_id = f.tenant_id
                           AND i.student_profile_id = f.student_profile_id
                           AND i.status IN ('issued', 'partial', 'paid', 'overdue'))
          ORDER BY f.ptp ASC, f.student_profile_id ASC
          LIMIT {TOP_RISKS}"
    )))
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;
    Ok(Json(PtpRecomputeDto {
        recomputed,
        top_risks,
    }))
}

#[derive(Deserialize)]
pub struct PtpListQuery {
    #[serde(flatten)]
    pub page: PageQuery,
    pub segment: Option<String>,
}

async fn ptp_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PtpListQuery>,
) -> Result<Json<Vec<FeePtpDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let segment = opt_enum(q.segment, "segment", &["polite", "standard", "human"])?;
    let (limit, offset) = (clamp_limit(q.page.limit), clamp_offset(q.page.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, FeePtpDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {PTP_COLS}
           FROM fee_ptp f
          WHERE f.tenant_id = $1
            AND ($2::text IS NULL OR f.segment = $2)
            AND EXISTS (SELECT 1 FROM invoices i
                         WHERE i.tenant_id = f.tenant_id
                           AND i.student_profile_id = f.student_profile_id
                           AND i.status IN ('issued', 'partial', 'paid', 'overdue'))
          ORDER BY f.ptp ASC, f.student_profile_id ASC
          LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(segment)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Triage — keyword classifier + routing queue
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TriageQueueDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub grievance_id: Option<Uuid>,
    pub category: String,
    pub urgency: String,
    pub assignee: Option<Uuid>,
    pub sla_due: Option<chrono::NaiveDate>,
    pub status: String,
    pub source_text: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const QUEUE_COLS: &str = "q.id, q.tenant_id, q.grievance_id, q.category, q.urgency, q.assignee,
       q.sla_due, q.status, q.source_text, q.created_at, q.updated_at";

const QUEUE_STATUSES: &[&str] = &["open", "assigned", "resolved"];
const QUEUE_URGENCIES: &[&str] = &["low", "norm", "high"];

/// (category, keyword stems) — first-match-wins on ties, list order is the
/// tie-break. Grievance-compatible categories (see 20260911000006).
const TRIAGE_KEYWORDS: &[(&str, &[&str])] = &[
    (
        "fees",
        &[
            "fee",
            "payment",
            "invoice",
            "refund",
            "due",
            "receipt",
            "installment",
        ],
    ),
    (
        "academic",
        &[
            "exam",
            "mark",
            "grade",
            "syllabus",
            "homework",
            "assignment",
            "result",
            "teacher",
            "test",
            "attendance",
            "class",
        ],
    ),
    (
        "transport",
        &["bus", "transport", "driver", "route", "pickup", "van"],
    ),
    (
        "bullying",
        &["bully", "harass", "threat", "fight", "abuse", "ragging"],
    ),
    (
        "facility",
        &[
            "toilet",
            "clean",
            "classroom",
            "lab",
            "library",
            "water",
            "electric",
            "fan",
            "building",
            "furniture",
            "window",
            "bench",
        ],
    ),
];

const URGENCY_HIGH_STEMS: &[&str] = &[
    "urgent", "immediat", "danger", "injur", "hospit", "emergenc", "police", "blood", "accident",
    "unconsci",
];
const URGENCY_SOFT_STEMS: &[&str] = &["minor", "cosmetic", "whenever", "someday", "suggest"];

/// Tokenise on non-alphanumerics and count DISTINCT keyword stems present per
/// category (presence, not frequency, keeps the stub stable).
fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

fn hits_for(tokens: &[String], stems: &[&str]) -> usize {
    stems
        .iter()
        .filter(|kw| tokens.iter().any(|t| t.starts_with(*kw)))
        .count()
}

/// Returns (category, urgency_from_text, hits_json). Bullying always forces
/// `high` at the call site; text urgency only picks high/soft otherwise.
fn classify_text(text: &str) -> (String, &'static str, Value) {
    let tokens = tokenize(text);
    let mut scored: Vec<(usize, &str)> = TRIAGE_KEYWORDS
        .iter()
        .map(|(cat, stems)| (hits_for(&tokens, stems), *cat))
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let category = scored
        .first()
        .map(|(_, c)| (*c).to_string())
        .unwrap_or_else(|| "other".to_string());
    let urgency = if URGENCY_HIGH_STEMS
        .iter()
        .any(|kw| tokens.iter().any(|t| t.starts_with(kw)))
    {
        "high"
    } else if URGENCY_SOFT_STEMS
        .iter()
        .any(|kw| tokens.iter().any(|t| t.starts_with(kw)))
    {
        "low"
    } else {
        "norm"
    };
    let hits = json!(scored
        .iter()
        .map(|(score, cat)| json!({ "category": cat, "score": score }))
        .collect::<Vec<_>>());
    (category, urgency, hits)
}

#[derive(Deserialize)]
pub struct TriageClassifyBody {
    pub grievance_id: Option<Uuid>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Serialize)]
pub struct TriageClassifyDto {
    pub grievance_id: Option<Uuid>,
    pub category: String,
    pub urgency: String,
    pub hits: Value,
    pub queue: TriageQueueDto,
}

async fn triage_classify(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<TriageClassifyBody>,
) -> Result<Json<TriageClassifyDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let (source_text, grievance_id) = match body.grievance_id {
        Some(gid) => {
            // Grievance mode: subject+description is the classification input;
            // the grievance row stays authoritative (source_text stays NULL).
            let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
                .await
                .map_err(internal)?;
            let text: Option<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(
                "SELECT g.subject, g.description FROM grievances g
                      WHERE g.id = $1 AND g.tenant_id = $2"
                    .to_string(),
            ))
            .bind(gid)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            tx.commit().await.map_err(internal)?;
            let (subject, description) = text.ok_or(ApiError::NotFound)?;
            (Some(format!("{subject} {description}")), Some(gid))
        }
        None => {
            let t = body.text.unwrap_or_default();
            let trimmed = t.trim();
            if trimmed.is_empty() {
                return Err(ApiError::Validation("grievance_id_or_text_required".into()));
            }
            if trimmed.chars().count() > 5000 {
                return Err(ApiError::Validation("text_too_long".into()));
            }
            (Some(trimmed.to_string()), None)
        }
    };

    let text = source_text.clone().unwrap_or_default();
    let (category, text_urgency, hits) = classify_text(&text);
    // Bullying always escalates regardless of wording.
    let urgency: &'static str = if category == "bullying" {
        "high"
    } else {
        text_urgency
    };
    // SLA: high -> +2 days, norm -> +7, low -> none.
    let sla_due_sql = "CASE $4 WHEN 'high' THEN CURRENT_DATE + 2
                        WHEN 'norm' THEN CURRENT_DATE + 7
                        ELSE NULL END";

    // Only the text-only branch persists its input (and it is validated to
    // <= 5000 chars above). A grievance-sourced row leaves source_text NULL:
    // the grievance stays authoritative, the text is not duplicated, and an
    // over-long grievance can no longer trip the column's CHECK constraint.
    let stored_source_text: Option<String> = match grievance_id {
        Some(_) => None,
        None => source_text,
    };

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Re-classifying the same grievance must refresh its open queue row
    // rather than pile up a second, independently-SLA'd duplicate.
    let mut existing_id: Option<Uuid> = None;
    if let Some(gid) = grievance_id {
        existing_id = sqlx::query_scalar(sqlx::AssertSqlSafe(
            "SELECT q.id FROM triage_queue q
              WHERE q.tenant_id = $1 AND q.grievance_id = $2 AND q.status <> 'resolved'
              ORDER BY q.created_at ASC, q.id ASC
              LIMIT 1
              FOR UPDATE OF q"
                .to_string(),
        ))
        .bind(tenant)
        .bind(gid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
    }
    let queue = if let Some(qid) = existing_id {
        sqlx::query_as::<_, TriageQueueDto>(sqlx::AssertSqlSafe(format!(
            "UPDATE triage_queue AS q
                SET category = $3, urgency = $4, sla_due = {sla_due_sql}, updated_at = now()
              WHERE q.id = $1 AND q.tenant_id = $2
             RETURNING {QUEUE_COLS}"
        )))
        .bind(qid)
        .bind(tenant)
        .bind(&category)
        .bind(urgency)
        .fetch_one(&mut *tx)
        .await
        .map_err(integrity_err)?
    } else {
        sqlx::query_as::<_, TriageQueueDto>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO triage_queue AS q
                 (tenant_id, grievance_id, category, urgency, sla_due, status, source_text)
             VALUES ($1, $2, $3, $4, {sla_due_sql}, 'open', $5)
             RETURNING {QUEUE_COLS}"
        )))
        .bind(tenant)
        .bind(grievance_id)
        .bind(&category)
        .bind(urgency)
        .bind(stored_source_text)
        .fetch_one(&mut *tx)
        .await
        .map_err(integrity_err)?
    };
    tx.commit().await.map_err(internal)?;

    Ok(Json(TriageClassifyDto {
        grievance_id,
        category,
        urgency: urgency.to_string(),
        hits,
        queue,
    }))
}

#[derive(Deserialize)]
pub struct TriageQueueQuery {
    #[serde(flatten)]
    pub page: PageQuery,
    pub status: Option<String>,
    pub urgency: Option<String>,
}

async fn triage_queue_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<TriageQueueQuery>,
) -> Result<Json<Vec<TriageQueueDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let status = opt_enum(q.status, "status", QUEUE_STATUSES)?;
    let urgency = opt_enum(q.urgency, "urgency", QUEUE_URGENCIES)?;
    let (limit, offset) = (clamp_limit(q.page.limit), clamp_offset(q.page.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, TriageQueueDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {QUEUE_COLS}
           FROM triage_queue q
          WHERE q.tenant_id = $1
            AND ($2::text IS NULL OR q.status = $2)
            AND ($3::text IS NULL OR q.urgency = $3)
          ORDER BY CASE q.urgency WHEN 'high' THEN 0 WHEN 'norm' THEN 1 ELSE 2 END ASC,
                   q.sla_due ASC NULLS LAST,
                   q.created_at ASC, q.id ASC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(status)
    .bind(urgency)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct TriageAssignBody {
    pub assignee: Uuid,
    pub status: Option<String>,
}

async fn triage_assign(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<TriageAssignBody>,
) -> Result<Json<TriageQueueDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let new_status = match opt_enum(body.status.clone(), "status", QUEUE_STATUSES)? {
        None => "assigned".to_string(),
        Some(st) => st,
    };
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let row = sqlx::query_as::<_, TriageQueueDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {QUEUE_COLS} FROM triage_queue q
          WHERE q.id = $1 AND q.tenant_id = $2
          FOR UPDATE OF q"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    if row.status == "resolved" {
        return Err(ApiError::Conflict("queue_item_resolved".into()));
    }

    // Assignee must be an active member of THIS tenant.
    let member: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(
        "SELECT EXISTS (SELECT 1 FROM tenant_memberships tm
          WHERE tm.tenant_id = $1 AND tm.user_id = $2 AND tm.status = 'active')"
            .to_string(),
    ))
    .bind(tenant)
    .bind(body.assignee)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !member {
        return Err(ApiError::Validation("assignee_not_tenant_member".into()));
    }

    let updated = sqlx::query_as::<_, TriageQueueDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE triage_queue AS q
            SET assignee = $3, status = $4, updated_at = now()
          WHERE q.id = $1 AND q.tenant_id = $2
         RETURNING {QUEUE_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(body.assignee)
    .bind(&new_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(updated))
}

// ---------------------------------------------------------------------------
// OCR — stub extractor + intake jobs + human review + duplicate fingerprints
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OcrJobDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub vault_doc_id: Option<Uuid>,
    pub file_key: String,
    pub status: String,
    pub extracted: Value,
    pub mismatches: Value,
    pub requested_by: Uuid,
    pub reviewed_by: Option<Uuid>,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const OCR_COLS: &str = "o.id, o.tenant_id, o.vault_doc_id, o.file_key, o.status, o.extracted,
       o.mismatches, o.requested_by, o.reviewed_by, o.reviewed_at, o.created_at, o.updated_at";

const OCR_STATUSES: &[&str] = &["pending", "running", "review", "approved", "rejected"];
const OCR_ACTIONS: &[&str] = &["approve", "reject"];

const OCR_MATCH_FIELDS: &[&str] = &["full_name", "dob"];

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn ocr_doc_type(base_lower: &str) -> &'static str {
    for (needle, doc_type) in [
        ("aadhaar", "aadhaar"),
        ("aadhar", "aadhaar"),
        ("marksheet", "marksheet"),
        ("marks", "marksheet"),
        ("birth", "birth_cert"),
        ("income", "income"),
        ("caste", "caste"),
        ("address", "address"),
        ("pan", "pan"),
    ] {
        if base_lower.contains(needle) {
            return doc_type;
        }
    }
    "other"
}

/// Regex-free date scan over the filename stem. Accepts YYYY-MM-DD and
/// DD-MM-YYYY shapes with -, / or . separators; returns (char position,
/// normalized YYYY-MM-DD). Deterministic.
fn scan_date(stem: &str) -> Option<(usize, String)> {
    let cs: Vec<char> = stem.chars().collect();
    let is_sep = |c: char| c == '-' || c == '/' || c == '.';
    for i in 0..cs.len() {
        for (a, b, c, day_first) in [(4usize, 2usize, 2usize, false), (2, 2, 4, true)] {
            let need = a + b + c + 2;
            if i + need > cs.len() {
                continue;
            }
            let seg = &cs[i..i + need];
            let s1: String = seg[..a].iter().collect();
            let p1 = seg[a];
            let s2: String = seg[a + 1..a + 1 + b].iter().collect();
            let p2 = seg[a + 1 + b];
            let s3: String = seg[a + b + 2..].iter().collect();
            if !is_sep(p1) || p1 != p2 {
                continue;
            }
            let digits = |t: &str| !t.is_empty() && t.chars().all(|x| x.is_ascii_digit());
            if !(digits(&s1) && digits(&s2) && digits(&s3)) {
                continue;
            }
            let (y, m, d) = if day_first {
                (s3.as_str(), s2.as_str(), s1.as_str())
            } else {
                (s1.as_str(), s2.as_str(), s3.as_str())
            };
            let yv: u32 = y.parse().ok()?;
            let mv: u32 = m.parse().ok()?;
            let dv: u32 = d.parse().ok()?;
            if (1900..=2100).contains(&yv) && (1..=12).contains(&mv) && (1..=31).contains(&dv) {
                return Some((i, format!("{y}-{m}-{d}")));
            }
        }
    }
    None
}

/// Capitalized alphabetic tokens before the date (max 5), joined by spaces.
fn extract_name(stem: &str, dob_pos: usize) -> Option<String> {
    let prefix: String = stem.chars().take(dob_pos).collect();
    let mut out: Vec<String> = Vec::new();
    for tok in prefix.split(|c: char| !c.is_ascii_alphabetic()) {
        if tok.chars().count() < 2 || out.len() >= 5 {
            continue;
        }
        let mut cs = tok.chars();
        match cs.next() {
            Some(first) => {
                let cap =
                    first.to_uppercase().collect::<String>() + cs.as_str().to_lowercase().as_str();
                out.push(cap);
            }
            None => continue,
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join(" "))
    }
}

/// The stub "model": doc_type from filename keywords, name + DOB from the
/// filename, a deterministic fake document number, and a confidence in
/// [0.5, 1.0] derived from how much was recognised. No network, no RNG.
fn stub_extract(file_key: &str) -> Value {
    let base = file_key.rsplit('/').next().unwrap_or(file_key);
    // Strip only a short final extension so dotted dates survive.
    let stem = match base.rsplit_once('.') {
        Some((head, ext))
            if ext.chars().count() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            head
        }
        _ => base,
    };
    let stem_lower = stem.to_lowercase();
    let doc_type = ocr_doc_type(&stem_lower);
    let date = scan_date(stem);
    let name = date.as_ref().and_then(|(pos, _)| extract_name(stem, *pos));
    let confidence = 0.5
        + if name.is_some() { 0.2 } else { 0.0 }
        + if date.is_some() { 0.2 } else { 0.0 }
        + if doc_type != "other" { 0.1 } else { 0.0 };
    json!({
        "engine": "stub-v1",
        "doc_type": doc_type,
        "full_name": name,
        "dob": date.as_ref().map(|(_, d)| d.clone()),
        "doc_number": format!("FAKE-{:06X}", fnv1a(&stem_lower) % 0xff_ffff),
        "confidence": round3(confidence),
    })
}

/// Identity fingerprint for duplicate detection, or `None` when the stub
/// recognised no identity at all. Without this guard every unrecognised upload
/// collapses onto the same `<type>|-|-` key and the duplicates console reports
/// unrelated files (`scan1.pdf`, `photo.jpg`) as a duplicate group.
fn doc_fingerprint(extracted: &Value) -> Option<String> {
    let name = extracted["full_name"].as_str();
    let dob = extracted["dob"].as_str();
    if name.is_none() && dob.is_none() {
        return None;
    }
    let name = name.unwrap_or("-").to_lowercase();
    let dob = dob.unwrap_or("-");
    let doc_type = extracted["doc_type"].as_str().unwrap_or("other");
    Some(format!("{doc_type}|{name}|{dob}"))
}

fn normalize_cmp(v: &str) -> String {
    v.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Compare the caller-supplied form JSON against the stub extraction for the
/// watched fields; every divergence becomes a mismatch record.
fn compute_mismatches(form: &Value, extracted: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(obj) = form.as_object() else {
        return out;
    };
    for field in OCR_MATCH_FIELDS {
        let Some(form_v) = obj.get(*field).and_then(Value::as_str) else {
            continue;
        };
        match extracted.get(*field).and_then(Value::as_str) {
            None => out.push(json!({
                "field": field, "form_value": form_v,
                "ocr_value": Value::Null, "reason": "not_extracted",
            })),
            Some(ocr_v) if normalize_cmp(ocr_v) != normalize_cmp(form_v) => out.push(json!({
                "field": field, "form_value": form_v,
                "ocr_value": ocr_v, "reason": "mismatch",
            })),
            _ => {}
        }
    }
    out
}

#[derive(Deserialize)]
pub struct OcrCreateBody {
    pub file_key: String,
    #[serde(default)]
    pub vault_doc_id: Option<Uuid>,
    #[serde(default)]
    pub form: Option<Value>,
}

#[derive(Deserialize)]
pub struct OcrListQuery {
    #[serde(flatten)]
    pub page: PageQuery,
    pub status: Option<String>,
}

async fn ocr_create(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<OcrCreateBody>,
) -> Result<Json<OcrJobDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let file_key = body.file_key.trim();
    if file_key.is_empty() {
        return Err(ApiError::Validation("file_key_required".into()));
    }
    if file_key.chars().count() > 1024 {
        return Err(ApiError::Validation("file_key_too_long".into()));
    }
    if let Some(form) = &body.form {
        if !form.is_object() {
            return Err(ApiError::Validation("form_must_be_object".into()));
        }
    }

    let extracted = stub_extract(file_key);
    let mismatches = body
        .form
        .as_ref()
        .map(|f| Value::Array(compute_mismatches(f, &extracted)))
        .unwrap_or_else(|| json!([]));
    // Mismatch against the submitted form -> needs human eyes.
    let status = if mismatches.as_array().is_some_and(|a| !a.is_empty()) {
        "review"
    } else {
        "pending"
    };
    let fingerprint = doc_fingerprint(&extracted);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    // Optional vault linkage (FK-less): must exist when provided; carries the
    // student profile onto the duplicate fingerprint row.
    let student_profile_id: Option<Uuid> = match body.vault_doc_id {
        None => None,
        Some(vid) => {
            let sp: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(
                "SELECT v.student_profile_id FROM document_vault v
                  WHERE v.id = $1 AND v.tenant_id = $2"
                    .to_string(),
            ))
            .bind(vid)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            sp.ok_or(ApiError::Validation("reference_not_found".into()))
                .map(Some)?
        }
    };

    let job = sqlx::query_as::<_, OcrJobDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO ocr_jobs AS o
             (tenant_id, vault_doc_id, file_key, status, extracted, mismatches, requested_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING {OCR_COLS}"
    )))
    .bind(tenant)
    .bind(body.vault_doc_id)
    .bind(file_key)
    .bind(status)
    .bind(&extracted)
    .bind(&mismatches)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;

    // Only fingerprintable extractions join the duplicate index; the ocr_jobs
    // row is written either way.
    if let Some(fp) = &fingerprint {
        sqlx::query(sqlx::AssertSqlSafe(
            "INSERT INTO ocr_duplicates (tenant_id, fingerprint, student_profile_id)
             VALUES ($1, $2, $3)"
                .to_string(),
        ))
        .bind(tenant)
        .bind(fp)
        .bind(student_profile_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }

    tx.commit().await.map_err(internal)?;
    Ok(Json(job))
}

async fn ocr_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<OcrListQuery>,
) -> Result<Json<Vec<OcrJobDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let status = opt_enum(q.status, "status", OCR_STATUSES)?;
    let (limit, offset) = (clamp_limit(q.page.limit), clamp_offset(q.page.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, OcrJobDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {OCR_COLS}
           FROM ocr_jobs o
          WHERE o.tenant_id = $1
            AND ($2::text IS NULL OR o.status = $2)
          ORDER BY o.created_at DESC, o.id DESC
          LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct OcrReviewBody {
    pub action: String,
}

async fn ocr_review(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<OcrReviewBody>,
) -> Result<Json<OcrJobDto>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let action = body.action.trim().to_lowercase();
    if !OCR_ACTIONS.contains(&action.as_str()) {
        return Err(ApiError::Validation("action_invalid".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let current: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(
        "SELECT o.status FROM ocr_jobs o
          WHERE o.id = $1 AND o.tenant_id = $2 FOR UPDATE OF o"
            .to_string(),
    ))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let status = current.ok_or(ApiError::NotFound)?;
    if !matches!(status.as_str(), "pending" | "review") {
        return Err(ApiError::Conflict("job_already_reviewed".into()));
    }
    let new_status = if action == "approve" {
        "approved"
    } else {
        "rejected"
    };

    let updated = sqlx::query_as::<_, OcrJobDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE ocr_jobs AS o
            SET status = $3, reviewed_by = $4, reviewed_at = now(), updated_at = now()
          WHERE o.id = $1 AND o.tenant_id = $2
         RETURNING {OCR_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(new_status)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(updated))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OcrDuplicateGroupDto {
    pub fingerprint: String,
    pub occurrences: i64,
    pub student_profile_id: Option<Uuid>,
    pub last_seen: chrono::DateTime<chrono::Utc>,
    pub sample_job_id: Uuid,
}

async fn ocr_duplicates_list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<OcrDuplicateGroupDto>>, ApiError> {
    let tenant = require_predict_staff(&ctx)?;
    let (limit, offset) = (clamp_limit(q.limit), clamp_offset(q.offset));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, OcrDuplicateGroupDto>(sqlx::AssertSqlSafe(
        "SELECT d.fingerprint,
                COUNT(*)::bigint AS occurrences,
                MAX(d.student_profile_id) AS student_profile_id,
                MAX(d.created_at) AS last_seen,
                MIN(d.id) AS sample_job_id
           FROM ocr_duplicates d
          WHERE d.tenant_id = $1
          GROUP BY d.fingerprint
         HAVING COUNT(*) > 1
          ORDER BY COUNT(*) DESC, d.fingerprint ASC
          LIMIT $2 OFFSET $3"
            .to_string(),
    ))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrecognised_documents_have_no_fingerprint() {
        // No date in the filename stem -> no name and no dob -> nothing that
        // could identify the document, so it must not join a duplicate group.
        assert_eq!(doc_fingerprint(&stub_extract("uploads/scan1.pdf")), None);
        assert_eq!(doc_fingerprint(&stub_extract("uploads/photo.jpg")), None);
        // A recognised doc_type on its own is still not an identity.
        assert_eq!(doc_fingerprint(&stub_extract("uploads/aadhaar.pdf")), None);
    }

    #[test]
    fn recognised_documents_fingerprint_by_identity() {
        let a = doc_fingerprint(&stub_extract("uploads/Ravi_Kumar_2005-03-01_aadhaar.pdf"));
        let b = doc_fingerprint(&stub_extract("scans/ravi_kumar_2005-03-01_aadhaar.pdf"));
        assert_eq!(a, b);
        assert_eq!(a.as_deref(), Some("aadhaar|ravi kumar|2005-03-01"));
    }
}
