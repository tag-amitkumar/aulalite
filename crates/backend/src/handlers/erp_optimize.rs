//! Phase F — optimization + ops intelligence, all tenant-scoped under RLS via
//! `db::begin_with_context` (same model as `handlers::erp_timetable`):
//!   * solver — POST /v1/optimize/solver runs a deterministic greedy-stub
//!     solver (round-robin room/time assignment avoiding clashes on
//!     room/teacher/group/subject key sets) and persists the job with its
//!     solution + score; GET /v1/optimize/solver/{id} fetches it.
//!   * workload — weekly per-teacher load derived (tolerantly) from
//!     `timetable_slots` (periods, back-to-back count, load index).
//!   * substitutes — free + same-subject candidate ranking for an absent
//!     teacher's slot, persisted into `substitute_offers`.
//!   * gps — batch telemetry ingest (≤500 positions, overspeed events
//!     derived), latest-position "live" read, and event feed. Parents are
//!     scoped to vehicles assigned to their linked children.
//!   * forecast — moving-average demand stub per item_kind/period.
//!   * hr — leave-spike + overload signal recompute from `staff_leaves` and
//!     `timetable_slots`.
//!   * family — POST /v1/family/ask: a parent (own-child enforced) or staff
//!     member asks a question; a deterministic stub RAG over
//!     circulars/invoices/attendance composes the answer + citations and the
//!     thread is logged in `family_threads`.
//!
//! Routes:
//!   * POST /v1/optimize/solver, GET /v1/optimize/solver/{id}
//!   * GET /v1/optimize/workload, POST /v1/optimize/workload/recompute
//!   * GET /v1/optimize/substitutes?slot_id=
//!   * POST /v1/optimize/gps/ingest, GET /v1/optimize/gps/live,
//!     GET /v1/optimize/gps/events
//!   * POST /v1/optimize/forecast/recompute, GET /v1/optimize/forecast
//!   * POST /v1/optimize/hr/recompute, GET /v1/optimize/hr
//!   * POST /v1/family/ask
//!
//! Gates: solver/workload/forecast/hr need `OrganizationManage`; substitutes
//! need `Teach`; GPS ingest needs `IntegrationsManage`; GPS live/events are
//! `Teach`/`OrganizationManage` or `ParentRead` (child-link scoped); family
//! ask is `ParentRead` (own child only) or staff.

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::BigDecimal;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

// ============================================================================
// Shared helpers
// ============================================================================

fn require_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

fn require_org_manage(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_teach(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_integrations_manage(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.has_capability(core_types::Capability::IntegrationsManage) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn f64_to_bd(v: f64) -> Result<BigDecimal, ApiError> {
    if !v.is_finite() {
        return Err(ApiError::Validation("numeric_not_finite".into()));
    }
    BigDecimal::from_str(&v.to_string()).map_err(|_| ApiError::Validation("numeric_invalid".into()))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn clamp_page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(50).clamp(1, 100),
        offset.unwrap_or(0).max(0),
    )
}

fn check_len(v: &str, max: usize, code: &str) -> Result<(), ApiError> {
    if v.chars().count() > max {
        return Err(ApiError::Validation(code.into()));
    }
    Ok(())
}

fn parse_week(s: &str) -> Result<NaiveDate, ApiError> {
    let d = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|_| ApiError::Validation("week_must_be_yyyy_mm_dd".into()))?;
    Ok(d - ChronoDuration::days(i64::from(d.weekday().num_days_from_monday())))
}

fn current_monday() -> NaiveDate {
    let today = Utc::now().date_naive();
    today - ChronoDuration::days(i64::from(today.weekday().num_days_from_monday()))
}

// ============================================================================
// Solver
// ============================================================================

#[derive(Serialize, Deserialize)]
struct SolverEntry {
    id: String,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    teacher: Option<String>,
    #[serde(default)]
    subject: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SolverInputSpec {
    entries: Vec<SolverEntry>,
    rooms: Vec<String>,
    #[serde(default)]
    days: Option<usize>,
    #[serde(default)]
    periods_per_day: Option<usize>,
}

#[derive(Deserialize)]
struct CreateSolverJob {
    kind: String,
    input: SolverInputSpec,
}

#[derive(sqlx::FromRow, Serialize)]
struct SolverJobDto {
    id: Uuid,
    kind: String,
    status: String,
    input: serde_json::Value,
    solution: Option<serde_json::Value>,
    score: Option<f64>,
    requested_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn validate_solver_spec(spec: &SolverInputSpec) -> Result<(usize, usize), ApiError> {
    if spec.entries.is_empty() {
        return Err(ApiError::Validation("entries_required".into()));
    }
    if spec.entries.len() > 500 {
        return Err(ApiError::Validation("too_many_entries".into()));
    }
    let mut ids = HashSet::new();
    for e in &spec.entries {
        let id = e.id.trim();
        if id.is_empty() {
            return Err(ApiError::Validation("entry_id_required".into()));
        }
        check_len(id, 100, "entry_id_too_long")?;
        if !ids.insert(id.to_string()) {
            return Err(ApiError::Validation("entry_id_duplicate".into()));
        }
        if let Some(g) = &e.group {
            if g.trim().is_empty() {
                return Err(ApiError::Validation("entry_group_invalid".into()));
            }
        }
        if let Some(t) = &e.teacher {
            if t.trim().is_empty() {
                return Err(ApiError::Validation("entry_teacher_invalid".into()));
            }
        }
        if let Some(s) = &e.subject {
            if s.trim().is_empty() {
                return Err(ApiError::Validation("entry_subject_invalid".into()));
            }
            check_len(s, 200, "entry_subject_too_long")?;
        }
    }
    if spec.rooms.is_empty() || spec.rooms.len() > 200 {
        return Err(ApiError::Validation("rooms_required".into()));
    }
    let mut room_set = HashSet::new();
    for r in &spec.rooms {
        let room = r.trim();
        if room.is_empty() {
            return Err(ApiError::Validation("room_name_required".into()));
        }
        check_len(room, 64, "room_name_too_long")?;
        if !room_set.insert(room.to_string()) {
            return Err(ApiError::Validation("room_name_duplicate".into()));
        }
    }
    let days = spec.days.unwrap_or(5);
    let ppd = spec.periods_per_day.unwrap_or(8);
    if !(1..=7).contains(&days) {
        return Err(ApiError::Validation("days_invalid".into()));
    }
    if !(1..=16).contains(&ppd) {
        return Err(ApiError::Validation("periods_per_day_invalid".into()));
    }
    Ok((days, ppd))
}

fn normalize_spec(spec: SolverInputSpec) -> SolverInputSpec {
    SolverInputSpec {
        entries: spec
            .entries
            .into_iter()
            .map(|mut e| {
                e.id = e.id.trim().to_string();
                e.group = e.group.map(|v| v.trim().to_string());
                e.teacher = e.teacher.map(|v| v.trim().to_string());
                e.subject = e.subject.map(|v| v.trim().to_string());
                e
            })
            .collect(),
        rooms: spec
            .rooms
            .into_iter()
            .map(|r| r.trim().to_string())
            .collect(),
        days: spec.days,
        periods_per_day: spec.periods_per_day,
    }
}

struct Placement {
    entry: String,
    room: String,
    day: usize,
    period: usize,
}

/// Deterministic greedy-stub: walk entries in input order; for each, scan
/// (day, period) slots and pick the first room (starting from a round-robin
/// offset) where the room and every clash key (group/teacher/subject) are
/// still free at that slot. No randomness, no wall-clock — same input always
/// yields the same solution.
fn solve(spec: &SolverInputSpec, days: usize, ppd: usize) -> (Vec<Placement>, Vec<String>) {
    let mut used_rooms: HashSet<(usize, usize, usize)> = HashSet::new();
    // Clash keys are interned once, so the hot loop compares small integers
    // instead of rebuilding and cloning a key vector per candidate room.
    let mut key_ids: HashMap<&str, usize> = HashMap::new();
    let mut used_keys: HashSet<(usize, usize, usize)> = HashSet::new();
    let mut placements = Vec::new();
    let mut unassigned = Vec::new();
    for e in &spec.entries {
        let keys: Vec<usize> = e
            .group
            .iter()
            .chain(e.teacher.iter())
            .chain(e.subject.iter())
            .map(|k| {
                let next = key_ids.len();
                *key_ids.entry(k.as_str()).or_insert(next)
            })
            .collect();
        let mut placed = false;
        'outer: for d in 0..days {
            for p in 0..ppd {
                // The clash keys do not vary with the room, so a taken
                // (day, period) is rejected before any room is scanned.
                if keys.iter().any(|k| used_keys.contains(&(*k, d, p))) {
                    continue;
                }
                let start = (d * ppd + p) % spec.rooms.len();
                for off in 0..spec.rooms.len() {
                    let ri = (start + off) % spec.rooms.len();
                    if used_rooms.contains(&(d, p, ri)) {
                        continue;
                    }
                    used_rooms.insert((d, p, ri));
                    for k in &keys {
                        used_keys.insert((*k, d, p));
                    }
                    placements.push(Placement {
                        entry: e.id.clone(),
                        room: spec.rooms[ri].clone(),
                        day: d,
                        period: p,
                    });
                    placed = true;
                    break 'outer;
                }
            }
        }
        if !placed {
            unassigned.push(e.id.clone());
        }
    }
    (placements, unassigned)
}

async fn create_solver_job(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateSolverJob>,
) -> Result<Json<SolverJobDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    if !matches!(body.kind.as_str(), "timetable" | "exam" | "routes") {
        return Err(ApiError::Validation("kind_invalid".into()));
    }
    let (days, ppd) = validate_solver_spec(&body.input)?;
    let spec = normalize_spec(body.input);
    let (placements, unassigned) = solve(&spec, days, ppd);
    let score = round4(placements.len() as f64 / spec.entries.len() as f64);
    let solution = serde_json::json!({
        "placements": placements
            .iter()
            .map(|p| serde_json::json!({
                "entry": p.entry,
                "room": p.room,
                "day": p.day,
                "period": p.period,
            }))
            .collect::<Vec<_>>(),
        "unassigned": unassigned,
        "days": days,
        "periods_per_day": ppd,
        "rooms": spec.rooms,
    });

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let job_id: Uuid = sqlx::query_scalar(
        "INSERT INTO solver_jobs (tenant_id, kind, input, status, requested_by) \
         VALUES ($1, $2, $3, 'queued', $4) RETURNING id",
    )
    .bind(tenant)
    .bind(&body.kind)
    .bind(serde_json::to_value(&spec).map_err(|_| ApiError::Validation("input_invalid".into()))?)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE solver_jobs SET status = 'done', solution = $2, score = $3, updated_at = now() \
         WHERE id = $1 AND tenant_id = $4",
    )
    .bind(job_id)
    .bind(&solution)
    .bind(f64_to_bd(score)?)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let job: SolverJobDto = sqlx::query_as(
        "SELECT id, kind, status, input, solution, score::float8 AS score, requested_by, \
                created_at, updated_at \
           FROM solver_jobs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(job))
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

async fn get_solver_job(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<SolverJobDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let job: Option<SolverJobDto> = sqlx::query_as(
        "SELECT id, kind, status, input, solution, score::float8 AS score, requested_by, \
                created_at, updated_at \
           FROM solver_jobs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(job.ok_or(ApiError::NotFound)?))
}

// ============================================================================
// Workload
// ============================================================================

#[derive(sqlx::FromRow, Serialize)]
struct WorkloadDto {
    teacher: Uuid,
    week_start: NaiveDate,
    periods: i32,
    back_to_back: i32,
    load_index: f64,
    computed_at: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
struct WorkloadQuery {
    #[serde(default)]
    week: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_workload(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<WorkloadQuery>,
) -> Result<Json<Vec<WorkloadDto>>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let week = match &q.week {
        Some(w) => parse_week(w)?,
        None => current_monday(),
    };
    let (limit, offset) = clamp_page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<WorkloadDto> = sqlx::query_as(
        "SELECT teacher, week_start, periods, back_to_back, load_index::float8 AS load_index, \
                computed_at \
           FROM workload_stats WHERE tenant_id = $1 AND week_start = $2 \
          ORDER BY load_index DESC, teacher ASC LIMIT $3 OFFSET $4",
    )
    .bind(tenant)
    .bind(week)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[derive(sqlx::FromRow)]
struct SlotLiteRow {
    teacher_id: Uuid,
    day_of_week: i16,
    starts_at: NaiveTime,
    ends_at: NaiveTime,
}

#[derive(Serialize)]
struct WorkloadRecomputeDto {
    week_start: NaiveDate,
    teachers: usize,
}

async fn recompute_workload(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<RecomputeWeekBody>,
) -> Result<Json<WorkloadRecomputeDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let week = match &body.week {
        Some(w) => parse_week(w)?,
        None => current_monday(),
    };
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Tolerant aggregation: any active slot with a teacher counts; slots with
    // no teacher, cancelled slots, and malformed rows are simply skipped.
    // Only slots whose validity window overlaps the requested week count, so
    // recomputing an older week no longer snapshots today's timetable under
    // that week's `week_start`.
    let week_end = week + ChronoDuration::days(6);
    let slots: Vec<SlotLiteRow> = sqlx::query_as(
        "SELECT teacher_id, day_of_week, starts_at, ends_at FROM timetable_slots \
          WHERE tenant_id = $1 AND status = 'active' AND teacher_id IS NOT NULL \
            AND valid_from <= $3 AND (valid_to IS NULL OR valid_to >= $2)",
    )
    .bind(tenant)
    .bind(week)
    .bind(week_end)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut agg: HashMap<Uuid, (i32, HashMap<i16, Vec<(NaiveTime, NaiveTime)>>)> = HashMap::new();
    for r in slots {
        let entry = agg.entry(r.teacher_id).or_default();
        entry.0 += 1;
        entry
            .1
            .entry(r.day_of_week)
            .or_default()
            .push((r.starts_at, r.ends_at));
    }
    let mut stats: Vec<(Uuid, i32, i32, f64)> = Vec::new();
    for (teacher, (periods, days)) in agg {
        let mut b2b = 0i32;
        for day_slots in days.into_values() {
            let mut sorted = day_slots;
            sorted.sort();
            for pair in sorted.windows(2) {
                if pair[0].1 == pair[1].0 {
                    b2b += 1;
                }
            }
        }
        let load = round2(periods as f64 + 0.5 * b2b as f64);
        stats.push((teacher, periods, b2b, load));
    }
    stats.sort_by(|a, b| {
        b.3.partial_cmp(&a.3)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    sqlx::query("DELETE FROM workload_stats WHERE tenant_id = $1 AND week_start = $2")
        .bind(tenant)
        .bind(week)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    for (teacher, periods, b2b, load) in &stats {
        sqlx::query(
            "INSERT INTO workload_stats \
                (tenant_id, teacher, week_start, periods, back_to_back, load_index, computed_at) \
             VALUES ($1, $2, $3, $4, $5, $6, now())",
        )
        .bind(tenant)
        .bind(teacher)
        .bind(week)
        .bind(periods)
        .bind(b2b)
        .bind(f64_to_bd(*load)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(WorkloadRecomputeDto {
        week_start: week,
        teachers: stats.len(),
    }))
}

#[derive(Deserialize, Default)]
struct RecomputeWeekBody {
    #[serde(default)]
    week: Option<String>,
}

// ============================================================================
// Substitutes
// ============================================================================

#[derive(Deserialize, Default)]
struct SubstituteQuery {
    #[serde(default)]
    slot_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SubstituteCandidateRow {
    candidate: Uuid,
    same_subject: bool,
    weekly_load: i64,
    score: f64,
}

#[derive(Serialize)]
struct SubstituteOfferDto {
    slot: Uuid,
    absent_teacher: Uuid,
    candidate: Uuid,
    same_subject: bool,
    weekly_load: i64,
    score: f64,
    status: String,
}

#[derive(sqlx::FromRow)]
#[allow(dead_code)]
struct SlotLite {
    id: Uuid,
    teacher_id: Option<Uuid>,
    subject: Option<String>,
    day_of_week: i16,
    starts_at: NaiveTime,
    ends_at: NaiveTime,
}

async fn list_substitutes(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<SubstituteQuery>,
) -> Result<Json<Vec<SubstituteOfferDto>>, ApiError> {
    require_teach(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let slot_id = q
        .slot_id
        .ok_or(ApiError::Validation("slot_id_required".into()))?;
    let limit = q.limit.unwrap_or(10).clamp(1, 25);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let slot: SlotLite = sqlx::query_as(
        "SELECT id, teacher_id, subject, day_of_week, starts_at, ends_at FROM timetable_slots \
          WHERE id = $1 AND tenant_id = $2 AND status = 'active'",
    )
    .bind(slot_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    let absent = slot
        .teacher_id
        .ok_or(ApiError::Validation("slot_has_no_teacher".into()))?;
    // Ranking stub: a candidate must be FREE at the slot window (no other
    // active, currently-valid slot overlapping that day/time); same-subject
    // teachers and lighter weekly loads score higher. The candidate pool is
    // the active staff roster UNIONed with whoever currently holds a slot, so
    // a teacher with no slots at all is reachable (and scores load 0), and the
    // score is computed in SQL so `LIMIT` keeps the best candidates rather
    // than the lowest UUIDs. Deterministic: score DESC then candidate UUID
    // ASC.
    let candidates: Vec<SubstituteCandidateRow> = sqlx::query_as(
        "WITH pool AS ( \
             SELECT sp.user_id AS teacher FROM staff_profiles sp \
              WHERE sp.tenant_id = $1 AND sp.status = 'active' \
              UNION \
             SELECT ts.teacher_id FROM timetable_slots ts \
              WHERE ts.tenant_id = $1 AND ts.status = 'active' \
                AND ts.teacher_id IS NOT NULL AND ts.valid_from <= CURRENT_DATE \
                AND (ts.valid_to IS NULL OR ts.valid_to >= CURRENT_DATE)) \
         SELECT c.teacher AS candidate, \
                COALESCE(BOOL_OR(ts.subject IS NOT NULL AND ts.subject = $3), false) \
                    AS same_subject, \
                COUNT(ts.id) AS weekly_load, \
                ((CASE WHEN COALESCE(BOOL_OR(ts.subject IS NOT NULL AND ts.subject = $3), \
                                     false) \
                       THEN 2.0 ELSE 0.0 END) \
                 + (10 - LEAST(COUNT(ts.id), 10)) / 10.0)::float8 AS score \
           FROM pool c \
           LEFT JOIN timetable_slots ts \
             ON ts.tenant_id = $1 AND ts.teacher_id = c.teacher \
            AND ts.status = 'active' AND ts.valid_from <= CURRENT_DATE \
            AND (ts.valid_to IS NULL OR ts.valid_to >= CURRENT_DATE) \
          WHERE c.teacher <> $2 \
            AND NOT EXISTS ( \
                SELECT 1 FROM timetable_slots s2 \
                 WHERE s2.tenant_id = $1 AND s2.status = 'active' \
                   AND s2.teacher_id = c.teacher AND s2.day_of_week = $4 \
                   AND s2.valid_from <= CURRENT_DATE \
                   AND (s2.valid_to IS NULL OR s2.valid_to >= CURRENT_DATE) \
                   AND s2.starts_at < $6 AND s2.ends_at > $5) \
          GROUP BY c.teacher \
          ORDER BY score DESC, candidate ASC \
          LIMIT $7",
    )
    .bind(tenant)
    .bind(absent)
    .bind(slot.subject.clone().unwrap_or_default())
    .bind(slot.day_of_week)
    .bind(slot.starts_at)
    .bind(slot.ends_at)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "DELETE FROM substitute_offers WHERE tenant_id = $1 AND slot = $2 AND status = 'proposed'",
    )
    .bind(tenant)
    .bind(slot_id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let mut out = Vec::with_capacity(candidates.len());
    for c in &candidates {
        let score = round2(c.score);
        sqlx::query(
            "INSERT INTO substitute_offers (tenant_id, slot, absent_teacher, candidate, score) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(tenant)
        .bind(slot_id)
        .bind(absent)
        .bind(c.candidate)
        .bind(f64_to_bd(score)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        out.push(SubstituteOfferDto {
            slot: slot_id,
            absent_teacher: absent,
            candidate: c.candidate,
            same_subject: c.same_subject,
            weekly_load: c.weekly_load,
            score,
            status: "proposed".into(),
        });
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

// ============================================================================
// GPS: ingest / live / events
// ============================================================================

#[derive(Deserialize)]
struct GpsPositionIn {
    vehicle: Uuid,
    lat: f64,
    lon: f64,
    #[serde(default)]
    speed: Option<i32>,
    #[serde(default)]
    recorded_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct GpsIngestBody {
    positions: Vec<GpsPositionIn>,
    #[serde(default)]
    speed_limit: Option<i32>,
}

#[derive(Serialize)]
struct GpsIngestResult {
    accepted: usize,
    events: usize,
}

async fn gps_ingest(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<GpsIngestBody>,
) -> Result<Json<GpsIngestResult>, ApiError> {
    require_integrations_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    if body.positions.is_empty() {
        return Err(ApiError::Validation("positions_required".into()));
    }
    if body.positions.len() > 500 {
        return Err(ApiError::Validation("too_many_positions".into()));
    }
    let limit = body.speed_limit.unwrap_or(80).clamp(1, 200);
    for p in &body.positions {
        if !p.lat.is_finite() || !(-90.0..=90.0).contains(&p.lat) {
            return Err(ApiError::Validation("lat_invalid".into()));
        }
        if !p.lon.is_finite() || !(-180.0..=180.0).contains(&p.lon) {
            return Err(ApiError::Validation("lon_invalid".into()));
        }
        if let Some(sp) = p.speed {
            if !(0..=400).contains(&sp) {
                return Err(ApiError::Validation("speed_invalid".into()));
            }
        }
    }
    // Build column vectors up front (so a bad element still fails the whole
    // batch before any transaction opens) and write the batch with one
    // statement per table instead of one round-trip per position.
    let mut vehicles: Vec<Uuid> = Vec::with_capacity(body.positions.len());
    let mut lats: Vec<BigDecimal> = Vec::with_capacity(body.positions.len());
    let mut lons: Vec<BigDecimal> = Vec::with_capacity(body.positions.len());
    let mut speeds: Vec<i32> = Vec::with_capacity(body.positions.len());
    let mut recorded_ats: Vec<DateTime<Utc>> = Vec::with_capacity(body.positions.len());
    let mut event_vehicles: Vec<Uuid> = Vec::new();
    let mut event_metas: Vec<serde_json::Value> = Vec::new();
    for p in &body.positions {
        vehicles.push(p.vehicle);
        lats.push(f64_to_bd(p.lat)?);
        lons.push(f64_to_bd(p.lon)?);
        speeds.push(p.speed.unwrap_or(0));
        recorded_ats.push(p.recorded_at.unwrap_or_else(Utc::now));
        if let Some(sp) = p.speed {
            if sp > limit {
                event_vehicles.push(p.vehicle);
                event_metas.push(serde_json::json!({ "speed": sp, "limit": limit }));
            }
        }
    }
    let events = event_vehicles.len();

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO gps_positions (tenant_id, vehicle, lat, lon, speed, recorded_at) \
         SELECT $1::uuid, v, la, lo, sp, ra \
           FROM UNNEST($2::uuid[], $3::numeric[], $4::numeric[], $5::int[], $6::timestamptz[]) \
                AS t(v, la, lo, sp, ra)",
    )
    .bind(tenant)
    .bind(&vehicles)
    .bind(&lats)
    .bind(&lons)
    .bind(&speeds)
    .bind(&recorded_ats)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if !event_vehicles.is_empty() {
        sqlx::query(
            "INSERT INTO geofence_events (tenant_id, vehicle, kind, meta) \
             SELECT $1::uuid, v, 'overspeed'::text, m \
               FROM UNNEST($2::uuid[], $3::jsonb[]) AS t(v, m)",
        )
        .bind(tenant)
        .bind(&event_vehicles)
        .bind(&event_metas)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(GpsIngestResult {
        accepted: body.positions.len(),
        events,
    }))
}

#[derive(sqlx::FromRow, Serialize)]
struct GpsPositionDto {
    vehicle: Uuid,
    lat: f64,
    lon: f64,
    speed: i32,
    recorded_at: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
struct GpsLiveQuery {
    #[serde(default)]
    vehicle_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

/// Staff (Teach/OrgManage) may watch the whole fleet; a Parent is scoped to
/// vehicles assigned (via transport route) to one of their linked children.
fn gps_view_gate(ctx: &RequestContext) -> Result<bool, ApiError> {
    if require_teach(ctx).is_ok() {
        return Ok(true);
    }
    if ctx.has_capability(core_types::Capability::ParentRead) {
        return Ok(false);
    }
    Err(ApiError::Forbidden)
}

async fn assert_parent_vehicle_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    parent: Uuid,
    vehicle: Uuid,
) -> Result<(), ApiError> {
    let scoped: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
            SELECT 1 FROM parent_links pl \
             JOIN student_profiles sp \
               ON sp.tenant_id = pl.tenant_id AND sp.user_id = pl.student_user_id \
             JOIN transport_assignments ta \
               ON ta.tenant_id = pl.tenant_id AND ta.student_profile_id = sp.id \
             JOIN transport_routes tr \
               ON tr.tenant_id = pl.tenant_id AND tr.id = ta.route_id \
            WHERE pl.tenant_id = $1 AND pl.parent_user_id = $2 AND tr.vehicle_id = $3)",
    )
    .bind(tenant)
    .bind(parent)
    .bind(vehicle)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if !scoped {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

async fn gps_live(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<GpsLiveQuery>,
) -> Result<Json<Vec<GpsPositionDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let staff_view = gps_view_gate(&ctx)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if !staff_view {
        let vehicle = q
            .vehicle_id
            .ok_or(ApiError::Validation("vehicle_id_required".into()))?;
        assert_parent_vehicle_scope(&mut tx, tenant, ctx.user_id, vehicle).await?;
    }
    let rows: Vec<GpsPositionDto> = sqlx::query_as(
        "SELECT DISTINCT ON (vehicle) vehicle, lat::float8 AS lat, lon::float8 AS lon, \
                speed, recorded_at \
           FROM gps_positions WHERE tenant_id = $1 \
            AND ($2::uuid IS NULL OR vehicle = $2) \
          ORDER BY vehicle, recorded_at DESC LIMIT $3",
    )
    .bind(tenant)
    .bind(if staff_view { q.vehicle_id } else { None })
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[derive(sqlx::FromRow, Serialize)]
struct GeofenceEventDto {
    id: Uuid,
    vehicle: Uuid,
    kind: String,
    meta: serde_json::Value,
    created_at: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
struct GpsEventsQuery {
    #[serde(default)]
    vehicle_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn gps_events(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<GpsEventsQuery>,
) -> Result<Json<Vec<GeofenceEventDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let staff_view = gps_view_gate(&ctx)?;
    let (limit, offset) = clamp_page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if !staff_view {
        let vehicle = q
            .vehicle_id
            .ok_or(ApiError::Validation("vehicle_id_required".into()))?;
        assert_parent_vehicle_scope(&mut tx, tenant, ctx.user_id, vehicle).await?;
    }
    let rows: Vec<GeofenceEventDto> = sqlx::query_as(
        "SELECT id, vehicle, kind, meta, created_at FROM geofence_events \
          WHERE tenant_id = $1 AND ($2::uuid IS NULL OR vehicle = $2) \
          ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4",
    )
    .bind(tenant)
    .bind(if staff_view { q.vehicle_id } else { None })
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ============================================================================
// Demand forecasts
// ============================================================================

#[derive(Deserialize)]
struct ForecastItemIn {
    #[serde(default)]
    item_ref: Option<Uuid>,
    #[serde(default)]
    history: Vec<f64>,
}

#[derive(Deserialize)]
struct ForecastRecomputeBody {
    item_kind: String,
    #[serde(default)]
    period_start: Option<String>,
    #[serde(default)]
    window: Option<usize>,
    items: Vec<ForecastItemIn>,
}

#[derive(Serialize)]
struct ForecastRecomputeDto {
    item_kind: String,
    period_start: NaiveDate,
    forecasts: usize,
}

fn validate_item_kind(kind: &str) -> Result<(), ApiError> {
    if matches!(kind, "inventory" | "library" | "canteen") {
        Ok(())
    } else {
        Err(ApiError::Validation("item_kind_invalid".into()))
    }
}

async fn recompute_forecast(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<ForecastRecomputeBody>,
) -> Result<Json<ForecastRecomputeDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    validate_item_kind(&body.item_kind)?;
    if body.items.is_empty() || body.items.len() > 100 {
        return Err(ApiError::Validation("items_required".into()));
    }
    let window = body.window.unwrap_or(4).clamp(1, 52);
    for item in &body.items {
        if item.history.len() > 52 {
            return Err(ApiError::Validation("history_too_long".into()));
        }
        for v in &item.history {
            if !v.is_finite() || *v < 0.0 {
                return Err(ApiError::Validation("history_invalid".into()));
            }
        }
    }
    let period = match &body.period_start {
        Some(p) => NaiveDate::parse_from_str(p.trim(), "%Y-%m-%d")
            .map_err(|_| ApiError::Validation("period_start_must_be_yyyy_mm_dd".into()))?,
        None => current_monday(),
    };
    // Moving-average stub: qty = mean of the last `window` history values
    // (empty history -> 0). Deterministic; `sarima_stub` is reserved for a
    // real model later.
    let rows: Vec<(Option<Uuid>, f64)> = body
        .items
        .iter()
        .map(|item| {
            let take = window.min(item.history.len());
            let slice = &item.history[item.history.len() - take..];
            let qty = if slice.is_empty() {
                0.0
            } else {
                round2(slice.iter().sum::<f64>() / slice.len() as f64)
            };
            (item.item_ref, qty)
        })
        .collect();
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    sqlx::query(
        "DELETE FROM demand_forecasts \
          WHERE tenant_id = $1 AND item_kind = $2 AND period_start = $3 AND method = 'rule'",
    )
    .bind(tenant)
    .bind(&body.item_kind)
    .bind(period)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for (item_ref, qty) in &rows {
        sqlx::query(
            "INSERT INTO demand_forecasts (tenant_id, item_kind, item_ref, period_start, qty, method) \
             VALUES ($1, $2, $3, $4, $5, 'rule')",
        )
        .bind(tenant)
        .bind(&body.item_kind)
        .bind(item_ref)
        .bind(period)
        .bind(f64_to_bd(*qty)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(ForecastRecomputeDto {
        item_kind: body.item_kind,
        period_start: period,
        forecasts: rows.len(),
    }))
}

#[derive(sqlx::FromRow, Serialize)]
struct ForecastDto {
    id: Uuid,
    item_kind: String,
    item_ref: Option<Uuid>,
    period_start: NaiveDate,
    qty: f64,
    method: String,
}

#[derive(Deserialize, Default)]
struct ForecastQuery {
    #[serde(default)]
    item_kind: Option<String>,
    #[serde(default)]
    period_start: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_forecast(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ForecastQuery>,
) -> Result<Json<Vec<ForecastDto>>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    if let Some(kind) = &q.item_kind {
        validate_item_kind(kind)?;
    }
    let period = match &q.period_start {
        Some(p) => Some(
            NaiveDate::parse_from_str(p.trim(), "%Y-%m-%d")
                .map_err(|_| ApiError::Validation("period_start_must_be_yyyy_mm_dd".into()))?,
        ),
        None => None,
    };
    let (limit, offset) = clamp_page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<ForecastDto> = sqlx::query_as(
        "SELECT id, item_kind, item_ref, period_start, qty::float8 AS qty, method \
           FROM demand_forecasts WHERE tenant_id = $1 \
            AND ($2::text IS NULL OR item_kind = $2) \
            AND ($3::date IS NULL OR period_start = $3) \
          ORDER BY period_start DESC, item_kind ASC, item_ref ASC NULLS LAST, id ASC \
          LIMIT $4 OFFSET $5",
    )
    .bind(tenant)
    .bind(q.item_kind.as_deref())
    .bind(period)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ============================================================================
// HR signals
// ============================================================================

#[derive(Serialize)]
struct HrRecomputeDto {
    staff: usize,
}

#[derive(sqlx::FromRow)]
struct HrProbeRow {
    staff: Uuid,
    leaves_30d: i64,
    periods: i64,
}

async fn recompute_hr_signals(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<HrRecomputeDto>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Leave-spike stub: >= 3 approved leave DAYS overlapping the last 30 days
    // — the overlap of each approved leave with that window is clipped and
    // summed, so one 21-day leave counts as 21 and not as 1. Overload stub:
    // >= 25 active timetable periods currently in their validity window. Both
    // thresholds are fixed so recompute is deterministic.
    let probes: Vec<HrProbeRow> = sqlx::query_as(
        "SELECT sp.id AS staff, \
                (SELECT COALESCE(SUM(GREATEST(0, \
                            (LEAST(l.ends_on, CURRENT_DATE) \
                             - GREATEST(l.starts_on, \
                                        (CURRENT_DATE - INTERVAL '30 days')::date)) + 1)), 0) \
                   FROM staff_leaves l \
                  WHERE l.tenant_id = sp.tenant_id AND l.staff_profile_id = sp.id \
                    AND l.status = 'approved' \
                    AND l.starts_on <= CURRENT_DATE \
                    AND l.ends_on >= CURRENT_DATE - INTERVAL '30 days')::bigint \
                    AS leaves_30d, \
                (SELECT COUNT(*) FROM timetable_slots ts \
                  WHERE ts.tenant_id = sp.tenant_id AND ts.teacher_id = sp.user_id \
                    AND ts.status = 'active' AND ts.valid_from <= CURRENT_DATE \
                    AND (ts.valid_to IS NULL OR ts.valid_to >= CURRENT_DATE)) AS periods \
           FROM staff_profiles sp \
          WHERE sp.tenant_id = $1 AND sp.status = 'active' \
          ORDER BY sp.id ASC",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    for p in &probes {
        let leave_spike = p.leaves_30d >= 3;
        let overload = p.periods >= 25;
        let note = format!("leaves_30d={};periods={}", p.leaves_30d, p.periods);
        sqlx::query(
            "INSERT INTO hr_signals (tenant_id, staff, leave_spike, overload, note, computed_at) \
             VALUES ($1, $2, $3, $4, $5, now()) \
             ON CONFLICT (tenant_id, staff) DO UPDATE \
                SET leave_spike = EXCLUDED.leave_spike, \
                    overload = EXCLUDED.overload, \
                    note = EXCLUDED.note, \
                    computed_at = now(), \
                    updated_at = now()",
        )
        .bind(tenant)
        .bind(p.staff)
        .bind(leave_spike)
        .bind(overload)
        .bind(note)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(HrRecomputeDto {
        staff: probes.len(),
    }))
}

#[derive(sqlx::FromRow, Serialize)]
struct HrSignalDto {
    staff: Uuid,
    leave_spike: bool,
    overload: bool,
    note: String,
    computed_at: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
struct HrQuery {
    #[serde(default)]
    leave_spike: Option<bool>,
    #[serde(default)]
    overload: Option<bool>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_hr_signals(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<HrQuery>,
) -> Result<Json<Vec<HrSignalDto>>, ApiError> {
    require_org_manage(&ctx)?;
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = clamp_page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<HrSignalDto> = sqlx::query_as(
        "SELECT staff, leave_spike, overload, note, computed_at FROM hr_signals \
          WHERE tenant_id = $1 \
            AND ($2::boolean IS NULL OR leave_spike = $2) \
            AND ($3::boolean IS NULL OR overload = $3) \
          ORDER BY staff ASC LIMIT $4 OFFSET $5",
    )
    .bind(tenant)
    .bind(q.leave_spike)
    .bind(q.overload)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ============================================================================
// Family Q&A (stub RAG)
// ============================================================================

#[derive(Deserialize)]
struct FamilyAskBody {
    student_profile_id: Uuid,
    question: String,
    #[serde(default)]
    channel: Option<String>,
}

#[derive(Serialize)]
struct Citation {
    kind: String,
    id: Uuid,
    label: String,
}

#[derive(Serialize)]
struct FamilyAskResponse {
    thread_id: Uuid,
    answer: String,
    citations: Vec<Citation>,
}

#[derive(sqlx::FromRow)]
struct CircularRefRow {
    id: Uuid,
    title: String,
}

#[derive(sqlx::FromRow)]
struct OpenInvoiceRow {
    id: Uuid,
    invoice_no: String,
    status: String,
    balance: f64,
}

async fn family_ask(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<FamilyAskBody>,
) -> Result<Json<FamilyAskResponse>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let staff = ctx.can_teach() || ctx.can_manage_organization();
    let parent_cap = ctx.has_capability(core_types::Capability::ParentRead);
    if !staff && !parent_cap {
        return Err(ApiError::Forbidden);
    }
    let channel = body.channel.unwrap_or_else(|| "portal".into());
    if !matches!(channel.as_str(), "wa" | "portal") {
        return Err(ApiError::Validation("channel_invalid".into()));
    }
    let question = body.question.trim().to_string();
    if question.is_empty() {
        return Err(ApiError::Validation("question_required".into()));
    }
    check_len(&question, 2000, "question_too_long")?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Parent-owns-child check (tolerant): a non-staff caller must have a
    // confirmed parent_links row to this student profile in this tenant.
    // Staff (Teach/OrgManage) may ask on behalf of any profile.
    if !staff {
        let linked: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
                SELECT 1 FROM student_profiles sp \
                 JOIN parent_links pl \
                   ON pl.tenant_id = sp.tenant_id AND pl.student_user_id = sp.user_id \
                WHERE pl.tenant_id = $1 AND pl.parent_user_id = $2 AND sp.id = $3)",
        )
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(body.student_profile_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !linked {
            return Err(ApiError::Forbidden);
        }
    }
    let student_user: Option<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM student_profiles WHERE id = $1 AND tenant_id = $2")
            .bind(body.student_profile_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
    let student_user = student_user.ok_or(ApiError::NotFound)?;

    // --- stub RAG: cite circulars (keyword overlap), open invoices and 30-day
    // attendance; compose a deterministic answer from those facts only.
    let question_words: Vec<String> = question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(|w| w.to_string())
        .collect();
    // A non-staff caller must not be able to enumerate notices it could not
    // fetch from /v1/comms/circulars, so parents see only the audience-wide
    // and parent notices. batch/program/campus rows need the per-cohort
    // checks `handlers::erp_comms` performs and are therefore left out here.
    let circulars: Vec<CircularRefRow> = sqlx::query_as(
        "SELECT id, title FROM circulars \
          WHERE tenant_id = $1 AND status = 'published' \
            AND ($2::boolean OR audience IN ('all', 'parents')) \
          ORDER BY published_at DESC NULLS LAST, created_at DESC LIMIT 25",
    )
    .bind(tenant)
    .bind(staff)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut scored_circulars: Vec<(usize, CircularRefRow)> = circulars
        .into_iter()
        .map(|c| {
            let title_lower = c.title.to_lowercase();
            let hits = question_words
                .iter()
                .filter(|w| title_lower.contains(w.as_str()))
                .count();
            (hits, c)
        })
        .filter(|(hits, _)| *hits > 0)
        .collect();
    scored_circulars.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored_circulars.truncate(3);

    // The count/balance/next-due sentence must describe EVERY open invoice,
    // not just the three that get cited below.
    let (open_count, open_balance, next_due_on): (i64, f64, Option<NaiveDate>) = sqlx::query_as(
        "SELECT COUNT(*)::int8, COALESCE(SUM(balance), 0)::float8, MIN(due_on) FROM invoices \
          WHERE tenant_id = $1 AND student_profile_id = $2 \
            AND status IN ('issued', 'partial', 'overdue')",
    )
    .bind(tenant)
    .bind(body.student_profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let invoices: Vec<OpenInvoiceRow> = sqlx::query_as(
        "SELECT id, invoice_no, status, balance::float8 AS balance FROM invoices \
          WHERE tenant_id = $1 AND student_profile_id = $2 \
            AND status IN ('issued', 'partial', 'overdue') \
          ORDER BY due_on ASC NULLS LAST, invoice_no ASC LIMIT 3",
    )
    .bind(tenant)
    .bind(body.student_profile_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    let attended: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM attendance \
          WHERE tenant_id = $1 AND user_id = $2 AND first_joined_at >= now() - INTERVAL '30 days'",
    )
    .bind(tenant)
    .bind(student_user)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let mut citations: Vec<Citation> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    if open_count == 0 {
        parts.push("No open fee dues were found for this student.".into());
    } else {
        let next_due = next_due_on
            .map(|d| d.to_string())
            .unwrap_or_else(|| "no due date".into());
        parts.push(format!(
            "{open_count} open invoice(s) with a balance of {open_balance:.2}; \
             next due {next_due}."
        ));
        if open_count > invoices.len() as i64 {
            let shown = invoices.len();
            parts.push(format!(
                "Showing the {shown} earliest of {open_count} invoice(s)."
            ));
        }
        for inv in &invoices {
            citations.push(Citation {
                kind: "invoice".into(),
                id: inv.id,
                label: format!(
                    "{} ({}, balance {:.2})",
                    inv.invoice_no, inv.status, inv.balance
                ),
            });
        }
    }
    parts.push(format!(
        "{attended} session(s) attended in the last 30 days."
    ));
    citations.push(Citation {
        kind: "attendance".into(),
        id: body.student_profile_id,
        label: "attendance, last 30 days".into(),
    });
    if scored_circulars.is_empty() {
        parts.push("No circular matched this question.".into());
    } else {
        let titles: Vec<String> = scored_circulars
            .iter()
            .map(|(_, c)| {
                let mut t = c.title.clone();
                if t.chars().count() > 120 {
                    t = t.chars().take(120).collect();
                }
                t
            })
            .collect();
        parts.push(format!("Related circular(s): {}.", titles.join("; ")));
        for (_, c) in &scored_circulars {
            citations.push(Citation {
                kind: "circular".into(),
                id: c.id,
                label: c.title.clone(),
            });
        }
    }
    let answer = parts.join(" ");

    // Log the thread: append the message, track the inbound question time.
    let message = serde_json::json!({
        "role": "parent",
        "question": question,
        "answer": answer,
        "citations": citations,
        "at": Utc::now().to_rfc3339(),
    });
    // Upsert rather than SELECT-then-INSERT: `FOR UPDATE` cannot lock a row
    // that does not exist yet, so two concurrent first-asks for the same
    // (parent, child, channel) would both take the INSERT branch and the
    // loser would abort the whole transaction on the unique key.
    let thread_id: Uuid = sqlx::query_scalar(
        "INSERT INTO family_threads \
            (tenant_id, parent, student_profile, channel, messages, last_inbound_at) \
         VALUES ($1, $2, $3, $4, jsonb_build_array($5::jsonb), now()) \
         ON CONFLICT (tenant_id, parent, student_profile, channel) DO UPDATE \
            SET messages = family_threads.messages || $5::jsonb, \
                last_inbound_at = now(), \
                updated_at = now() \
         RETURNING id",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(body.student_profile_id)
    .bind(&channel)
    .bind(&message)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(FamilyAskResponse {
        thread_id,
        answer,
        citations,
    }))
}

// ============================================================================
// Router
// ============================================================================

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/optimize/solver", routing::post(create_solver_job))
        .route("/v1/optimize/solver/{id}", routing::get(get_solver_job))
        .route("/v1/optimize/workload", routing::get(list_workload))
        .route(
            "/v1/optimize/workload/recompute",
            routing::post(recompute_workload),
        )
        .route("/v1/optimize/substitutes", routing::get(list_substitutes))
        .route("/v1/optimize/gps/ingest", routing::post(gps_ingest))
        .route("/v1/optimize/gps/live", routing::get(gps_live))
        .route("/v1/optimize/gps/events", routing::get(gps_events))
        .route(
            "/v1/optimize/forecast/recompute",
            routing::post(recompute_forecast),
        )
        .route("/v1/optimize/forecast", routing::get(list_forecast))
        .route(
            "/v1/optimize/hr/recompute",
            routing::post(recompute_hr_signals),
        )
        .route("/v1/optimize/hr", routing::get(list_hr_signals))
        .route("/v1/family/ask", routing::post(family_ask))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, teacher: Option<&str>) -> SolverEntry {
        SolverEntry {
            id: id.to_string(),
            group: None,
            teacher: teacher.map(str::to_string),
            subject: None,
        }
    }

    #[test]
    fn solve_never_double_books_a_clash_key_or_a_room() {
        let spec = SolverInputSpec {
            entries: vec![
                entry("a", Some("t1")),
                entry("b", Some("t1")),
                entry("c", Some("t2")),
            ],
            rooms: vec!["r1".into(), "r2".into()],
            days: Some(1),
            periods_per_day: Some(2),
        };
        let (placements, unassigned) = solve(&spec, 1, 2);
        assert!(unassigned.is_empty());
        assert_eq!(placements.len(), 3);
        // The two entries sharing teacher "t1" must land in different periods.
        let t1: Vec<usize> = placements
            .iter()
            .filter(|p| p.entry == "a" || p.entry == "b")
            .map(|p| p.period)
            .collect();
        assert_eq!(t1.len(), 2);
        assert_ne!(t1[0], t1[1]);
        // No room is reused within the same (day, period).
        let mut seen: HashSet<(usize, usize, &str)> = HashSet::new();
        for p in &placements {
            assert!(seen.insert((p.day, p.period, p.room.as_str())));
        }
    }

    #[test]
    fn solve_reports_entries_it_cannot_place() {
        let spec = SolverInputSpec {
            entries: vec![entry("a", Some("t1")), entry("b", Some("t1"))],
            rooms: vec!["r1".into()],
            days: Some(1),
            periods_per_day: Some(1),
        };
        let (placements, unassigned) = solve(&spec, 1, 1);
        assert_eq!(placements.len(), 1);
        assert_eq!(unassigned, vec!["b".to_string()]);
    }
}
