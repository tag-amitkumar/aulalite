// crates/backend/src/handlers/erp_timetable.rs
//! Phase 4 ERP: timetable + facilities — rooms, weekly timetable slots with
//! teacher/room/batch conflict detection, and one-off room bookings with
//! overlap checks.
//!
//! Routes (all under the authed router; `RequestContext` comes from `Extension`):
//!   * GET    /v1/rooms                        — list (teach+)
//!   * POST   /v1/rooms                        — create (members-manage / org-manage)
//!   * GET    /v1/rooms/{id}                   — read (teach+)
//!   * PATCH  /v1/rooms/{id}                   — update (members-manage / org-manage)
//!   * DELETE /v1/rooms/{id}                   — delete (members-manage / org-manage)
//!   * GET    /v1/timetable?batch_id=&teacher_id=&room_id=&day= — list (any tenant member)
//!   * POST   /v1/timetable                    — create (teach / members-manage / org-manage)
//!   * GET    /v1/timetable/{id}               — read (any tenant member)
//!   * PATCH  /v1/timetable/{id}               — update (teach+; re-checks conflicts)
//!   * DELETE /v1/timetable/{id}               — delete (teach+)
//!   * GET    /v1/room-bookings?room_id=&from=&to= — list (any tenant member)
//!   * POST   /v1/room-bookings                — book (teach / members-manage / org-manage)
//!   * GET    /v1/room-bookings/{id}           — read (any tenant member)
//!   * PATCH  /v1/room-bookings/{id}           — update (owner or members-manage / org-manage)
//!   * DELETE /v1/room-bookings/{id}           — delete (owner or members-manage / org-manage)
//!
//! Every query runs inside a tx with the RLS GUCs set
//! (`db::begin_with_context` / `db::set_request_guc`), so the
//! `tenant_isolation` policies apply under the `aulalite_app` role.
use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

/// Far-future sentinel for open-ended `valid_to` in slot conflict checks.
const MAX_VALID_TO: NaiveDate = match NaiveDate::from_ymd_opt(9999, 12, 31) {
    Some(d) => d,
    None => NaiveDate::MAX,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/rooms", routing::get(list_rooms).post(create_room))
        .route(
            "/v1/rooms/{id}",
            routing::get(get_room).patch(patch_room).delete(delete_room),
        )
        .route("/v1/timetable", routing::get(list_slots).post(create_slot))
        .route(
            "/v1/timetable/{id}",
            routing::get(get_slot).patch(patch_slot).delete(delete_slot),
        )
        .route(
            "/v1/room-bookings",
            routing::get(list_bookings).post(create_booking),
        )
        .route(
            "/v1/room-bookings/{id}",
            routing::get(get_booking)
                .patch(patch_booking)
                .delete(delete_booking),
        )
}

// ============================================================================
// Shared helpers
// ============================================================================

fn tenant_of(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

fn require_tenant_member(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    tenant_of(ctx)
}

fn require_teach_or_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_manage_members() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_facility_admin(ctx: &RequestContext) -> Result<(), ApiError> {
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

/// Accept `HH:MM` or `HH:MM:SS` from API clients; the DB stores `TIME`.
fn parse_time(s: &str) -> Result<NaiveTime, ApiError> {
    NaiveTime::parse_from_str(s, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
        .map_err(|_| ApiError::Validation("invalid_time_format".into()))
}

fn validate_day(day: i16) -> Result<(), ApiError> {
    if (0..=6).contains(&day) {
        Ok(())
    } else {
        Err(ApiError::Validation("day_of_week_invalid".into()))
    }
}

// ============================================================================
// Rooms
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct RoomRow {
    id: Uuid,
    tenant_id: Uuid,
    campus_id: Option<Uuid>,
    name: String,
    code: String,
    capacity: i32,
    kind: String,
    facilities: serde_json::Value,
    active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct RoomDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub campus_id: Option<Uuid>,
    pub name: String,
    pub code: String,
    pub capacity: i32,
    pub kind: String,
    pub facilities: serde_json::Value,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<RoomRow> for RoomDto {
    fn from(r: RoomRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            campus_id: r.campus_id,
            name: r.name,
            code: r.code,
            capacity: r.capacity,
            kind: r.kind,
            facilities: r.facilities,
            active: r.active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const ROOM_COLS: &str =
    "id, tenant_id, campus_id, name, code, capacity, kind, facilities, active, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateRoom {
    pub campus_id: Option<Uuid>,
    pub name: String,
    pub code: String,
    pub capacity: i32,
    pub kind: Option<String>,
    pub facilities: Option<serde_json::Value>,
    pub active: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct PatchRoom {
    pub campus_id: Option<Uuid>,
    pub name: Option<String>,
    pub code: Option<String>,
    pub capacity: Option<i32>,
    pub kind: Option<String>,
    pub facilities: Option<serde_json::Value>,
    pub active: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct RoomListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub active: Option<bool>,
    pub search: Option<String>,
}

fn validate_room_kind(v: &str) -> Result<(), ApiError> {
    if matches!(v, "classroom" | "lab" | "auditorium" | "sports") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_room_kind".into()))
    }
}

async fn list_rooms(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RoomListQuery>,
) -> Result<Json<Vec<RoomDto>>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    if !ctx.can_teach() && !ctx.can_manage_members() && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {ROOM_COLS} FROM rooms
          WHERE tenant_id = $1
            AND ($2::boolean IS NULL OR active = $2)
            AND ($3::text IS NULL
                 OR name ILIKE '%' || $3 || '%'
                 OR code ILIKE '%' || $3 || '%')
          ORDER BY name, id
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.active)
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

async fn create_room(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateRoom>,
) -> Result<Json<RoomDto>, ApiError> {
    require_facility_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let name = b.name.trim();
    let code = b.code.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    if code.is_empty() {
        return Err(ApiError::Validation("code_required".into()));
    }
    if b.capacity <= 0 {
        return Err(ApiError::Validation("capacity_invalid".into()));
    }
    let kind = b.kind.as_deref().unwrap_or("classroom");
    validate_room_kind(kind)?;
    let facilities = b.facilities.unwrap_or(serde_json::json!({}));
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO rooms (tenant_id, campus_id, name, code, capacity, kind, facilities, active)
         VALUES ($1, $2, $3, $4, $5, $6, $7, COALESCE($8, true))
         RETURNING {ROOM_COLS}"
    )))
    .bind(tenant)
    .bind(b.campus_id)
    .bind(name)
    .bind(code)
    .bind(b.capacity)
    .bind(kind)
    .bind(facilities)
    .bind(b.active)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "room_code_taken"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn get_room(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<RoomDto>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    if !ctx.can_teach() && !ctx.can_manage_members() && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {ROOM_COLS} FROM rooms WHERE id = $1 AND tenant_id = $2"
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

async fn patch_room(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchRoom>,
) -> Result<Json<RoomDto>, ApiError> {
    require_facility_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(ref k) = b.kind {
        validate_room_kind(k)?;
    }
    if let Some(c) = b.capacity {
        if c <= 0 {
            return Err(ApiError::Validation("capacity_invalid".into()));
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
    let row = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE rooms SET
            campus_id = COALESCE($2, campus_id),
            name = COALESCE($3, name),
            code = COALESCE($4, code),
            capacity = COALESCE($5, capacity),
            kind = COALESCE($6, kind),
            facilities = COALESCE($7, facilities),
            active = COALESCE($8, active),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $9
          RETURNING {ROOM_COLS}"
    )))
    .bind(id)
    .bind(b.campus_id)
    .bind(b.name.as_deref().map(str::trim))
    .bind(b.code.as_deref().map(str::trim))
    .bind(b.capacity)
    .bind(b.kind.as_deref())
    .bind(b.facilities)
    .bind(b.active)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "room_code_taken"))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn delete_room(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_facility_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Slots referencing the room are SET NULL by the FK; bookings CASCADE.
    let res = sqlx::query("DELETE FROM rooms WHERE id = $1 AND tenant_id = $2")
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
// Timetable slots
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct SlotRow {
    id: Uuid,
    tenant_id: Uuid,
    batch_id: Uuid,
    academic_year_id: Option<Uuid>,
    term_id: Option<Uuid>,
    day_of_week: i16,
    starts_at: NaiveTime,
    ends_at: NaiveTime,
    course_id: Option<Uuid>,
    subject: Option<String>,
    teacher_id: Option<Uuid>,
    room_id: Option<Uuid>,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct SlotDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub batch_id: Uuid,
    pub academic_year_id: Option<Uuid>,
    pub term_id: Option<Uuid>,
    pub day_of_week: i16,
    pub starts_at: NaiveTime,
    pub ends_at: NaiveTime,
    pub course_id: Option<Uuid>,
    pub subject: Option<String>,
    pub teacher_id: Option<Uuid>,
    pub room_id: Option<Uuid>,
    pub valid_from: NaiveDate,
    pub valid_to: Option<NaiveDate>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<SlotRow> for SlotDto {
    fn from(r: SlotRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            batch_id: r.batch_id,
            academic_year_id: r.academic_year_id,
            term_id: r.term_id,
            day_of_week: r.day_of_week,
            starts_at: r.starts_at,
            ends_at: r.ends_at,
            course_id: r.course_id,
            subject: r.subject,
            teacher_id: r.teacher_id,
            room_id: r.room_id,
            valid_from: r.valid_from,
            valid_to: r.valid_to,
            status: r.status,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const SLOT_COLS: &str = "id, tenant_id, batch_id, academic_year_id, term_id, day_of_week, starts_at, ends_at, course_id, subject, teacher_id, room_id, valid_from, valid_to, status, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateSlot {
    pub batch_id: Uuid,
    pub academic_year_id: Option<Uuid>,
    pub term_id: Option<Uuid>,
    pub day_of_week: i16,
    pub starts_at: String,
    pub ends_at: String,
    pub course_id: Option<Uuid>,
    pub subject: Option<String>,
    pub teacher_id: Option<Uuid>,
    pub room_id: Option<Uuid>,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchSlot {
    pub day_of_week: Option<i16>,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub course_id: Option<Uuid>,
    pub subject: Option<String>,
    pub teacher_id: Option<Uuid>,
    pub room_id: Option<Uuid>,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct SlotListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub batch_id: Option<Uuid>,
    pub teacher_id: Option<Uuid>,
    pub room_id: Option<Uuid>,
    pub day_of_week: Option<i16>,
    pub status: Option<String>,
}

fn validate_slot_status(v: &str) -> Result<(), ApiError> {
    if matches!(v, "active" | "cancelled") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_slot_status".into()))
    }
}

struct ResolvedSlot {
    day_of_week: i16,
    starts_at: NaiveTime,
    ends_at: NaiveTime,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
}

/// Two half-open time ranges overlap iff a.start < b.end && b.start < a.end.
/// Two date ranges overlap iff a.from <= b.to && (a.to IS NULL || b.from <= a.to).
/// Cancelled slots never conflict.
///
/// Concurrency note: the probes below use `SELECT ... FOR UPDATE` to lock any
/// conflicting row, and callers lock the room row being written (see
/// `verify_slot_refs` / `require_active_room`). This narrows the
/// check-then-insert race under READ COMMITTED but cannot fully close the
/// phantom-insert race for two concurrent non-overlapping-read inserts.
/// True serializability needs a Postgres EXCLUDE exclusion constraint on
/// (batch/teacher/room, day, time range, date range) — kept as a future
/// migration; until then the row locks give best-effort serialization.
async fn check_slot_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    exclude_id: Option<Uuid>,
    batch_id: Uuid,
    teacher_id: Option<Uuid>,
    room_id: Option<Uuid>,
    slot: &ResolvedSlot,
) -> Result<(), ApiError> {
    // A NULL valid_to means open-ended; compare against a far-future sentinel.
    let valid_to_or_max = slot.valid_to.unwrap_or(MAX_VALID_TO);
    // --- batch dimension ---
    let hit: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM timetable_slots
          WHERE tenant_id = $1 AND status = 'active'
            AND day_of_week = $2
            AND starts_at < $3 AND ends_at > $4
            AND valid_from <= $5 AND (valid_to IS NULL OR valid_to >= $6)
            AND batch_id = $7
            AND ($8::uuid IS NULL OR id <> $8)
          LIMIT 1 FOR UPDATE",
    )
    .bind(tenant)
    .bind(slot.day_of_week)
    .bind(slot.ends_at)
    .bind(slot.starts_at)
    .bind(valid_to_or_max)
    .bind(slot.valid_from)
    .bind(batch_id)
    .bind(exclude_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if hit.is_some() {
        return Err(ApiError::Conflict("timetable_conflict_batch".into()));
    }
    // --- teacher dimension ---
    if let Some(teacher) = teacher_id {
        let hit: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM timetable_slots
              WHERE tenant_id = $1 AND status = 'active'
                AND day_of_week = $2
                AND starts_at < $3 AND ends_at > $4
                AND valid_from <= $5 AND (valid_to IS NULL OR valid_to >= $6)
                AND teacher_id = $7
                AND ($8::uuid IS NULL OR id <> $8)
              LIMIT 1 FOR UPDATE",
        )
        .bind(tenant)
        .bind(slot.day_of_week)
        .bind(slot.ends_at)
        .bind(slot.starts_at)
        .bind(valid_to_or_max)
        .bind(slot.valid_from)
        .bind(teacher)
        .bind(exclude_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        if hit.is_some() {
            return Err(ApiError::Conflict("timetable_conflict_teacher".into()));
        }
    }
    // --- room dimension ---
    if let Some(room) = room_id {
        let hit: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM timetable_slots
              WHERE tenant_id = $1 AND status = 'active'
                AND day_of_week = $2
                AND starts_at < $3 AND ends_at > $4
                AND valid_from <= $5 AND (valid_to IS NULL OR valid_to >= $6)
                AND room_id = $7
                AND ($8::uuid IS NULL OR id <> $8)
              LIMIT 1 FOR UPDATE",
        )
        .bind(tenant)
        .bind(slot.day_of_week)
        .bind(slot.ends_at)
        .bind(slot.starts_at)
        .bind(valid_to_or_max)
        .bind(slot.valid_from)
        .bind(room)
        .bind(exclude_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        if hit.is_some() {
            return Err(ApiError::Conflict("timetable_conflict_room".into()));
        }
    }
    Ok(())
}

async fn verify_slot_refs(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    course_id: Option<Uuid>,
    teacher_id: Option<Uuid>,
    room_id: Option<Uuid>,
) -> Result<(), ApiError> {
    if let Some(cid) = course_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM courses WHERE id = $1 AND tenant_id = $2")
                .bind(cid)
                .bind(tenant)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        if found.is_none() {
            return Err(ApiError::Validation("course_not_found".into()));
        }
    }
    if let Some(tid) = teacher_id {
        // Membership, not bare existence: `users` is global and carries no RLS
        // policy, so `SELECT id FROM users` would accept another tenant's id.
        let found: Option<bool> = sqlx::query_scalar(
            "SELECT true FROM tenant_memberships
              WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
        )
        .bind(tenant)
        .bind(tid)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        if found.is_none() {
            return Err(ApiError::Validation("teacher_not_found".into()));
        }
    }
    if let Some(rid) = room_id {
        // Lock the room row being written so concurrent slot inserts for the
        // same room serialize (see check_slot_conflicts concurrency note).
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT active FROM rooms WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
        )
        .bind(rid)
        .bind(tenant)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        match active {
            None => return Err(ApiError::Validation("room_not_found".into())),
            Some(false) => return Err(ApiError::Validation("room_inactive".into())),
            Some(true) => {}
        }
    }
    Ok(())
}

async fn list_slots(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<SlotListQuery>,
) -> Result<Json<Vec<SlotDto>>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    if let Some(day) = q.day_of_week {
        validate_day(day)?;
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, SlotRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {SLOT_COLS} FROM timetable_slots
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR batch_id = $2)
            AND ($3::uuid IS NULL OR teacher_id = $3)
            AND ($4::uuid IS NULL OR room_id = $4)
            AND ($5::smallint IS NULL OR day_of_week = $5)
            AND ($6::text IS NULL OR status = $6)
          ORDER BY day_of_week, starts_at, id
          LIMIT $7 OFFSET $8"
    )))
    .bind(tenant)
    .bind(q.batch_id)
    .bind(q.teacher_id)
    .bind(q.room_id)
    .bind(q.day_of_week)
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

async fn create_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateSlot>,
) -> Result<Json<SlotDto>, ApiError> {
    require_teach_or_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    validate_day(b.day_of_week)?;
    let starts_at = parse_time(&b.starts_at)?;
    let ends_at = parse_time(&b.ends_at)?;
    if ends_at <= starts_at {
        return Err(ApiError::Validation("ends_at_before_starts_at".into()));
    }
    let valid_from = b.valid_from.unwrap_or_else(|| Utc::now().date_naive());
    if let Some(to) = b.valid_to {
        if to < valid_from {
            return Err(ApiError::Validation("valid_to_before_valid_from".into()));
        }
    }
    let status = b.status.as_deref().unwrap_or("active");
    validate_slot_status(status)?;
    if let Some(ref subject) = b.subject {
        if subject.chars().count() > 200 {
            return Err(ApiError::Validation("subject_too_long".into()));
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
    verify_slot_refs(&mut tx, tenant, b.course_id, b.teacher_id, b.room_id).await?;
    // Lock the batch row being written so concurrent slot inserts for the same
    // batch serialize alongside the room lock above and the FOR UPDATE conflict
    // probes below — and reject an unknown or foreign batch outright:
    // `timetable_slots.batch_id` is a bare UUID with *no* foreign key at all,
    // so this probe is the only thing between the caller and a slot pinned to
    // another tenant's batch (or to a batch id that never existed).
    let batch: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM batches WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
            .bind(b.batch_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    if batch.is_none() {
        return Err(ApiError::Validation("batch_not_found".into()));
    }
    let resolved = ResolvedSlot {
        day_of_week: b.day_of_week,
        starts_at,
        ends_at,
        valid_from,
        valid_to: b.valid_to,
    };
    if status == "active" {
        check_slot_conflicts(
            &mut tx,
            tenant,
            None,
            b.batch_id,
            b.teacher_id,
            b.room_id,
            &resolved,
        )
        .await?;
    }
    let row = sqlx::query_as::<_, SlotRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO timetable_slots
            (tenant_id, batch_id, academic_year_id, term_id, day_of_week,
             starts_at, ends_at, course_id, subject, teacher_id, room_id,
             valid_from, valid_to, status)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         RETURNING {SLOT_COLS}"
    )))
    .bind(tenant)
    .bind(b.batch_id)
    .bind(b.academic_year_id)
    .bind(b.term_id)
    .bind(b.day_of_week)
    .bind(starts_at)
    .bind(ends_at)
    .bind(b.course_id)
    .bind(b.subject.as_deref())
    .bind(b.teacher_id)
    .bind(b.room_id)
    .bind(valid_from)
    .bind(b.valid_to)
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "slot_conflict"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn get_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<SlotDto>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, SlotRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {SLOT_COLS} FROM timetable_slots WHERE id = $1 AND tenant_id = $2"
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

async fn patch_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchSlot>,
) -> Result<Json<SlotDto>, ApiError> {
    require_teach_or_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    if let Some(day) = b.day_of_week {
        validate_day(day)?;
    }
    if let Some(ref v) = b.status {
        validate_slot_status(v)?;
    }
    // Same ceiling create_slot applies — `subject` is plain TEXT in the DB.
    if let Some(ref subject) = b.subject {
        if subject.chars().count() > 200 {
            return Err(ApiError::Validation("subject_too_long".into()));
        }
    }
    let starts_at = b.starts_at.as_deref().map(parse_time).transpose()?;
    let ends_at = b.ends_at.as_deref().map(parse_time).transpose()?;

    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let current = sqlx::query_as::<_, SlotRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {SLOT_COLS} FROM timetable_slots WHERE id = $1 AND tenant_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or(ApiError::NotFound)?;

    let new_starts = starts_at.unwrap_or(current.starts_at);
    let new_ends = ends_at.unwrap_or(current.ends_at);
    if new_ends <= new_starts {
        return Err(ApiError::Validation("ends_at_before_starts_at".into()));
    }
    let new_day = b.day_of_week.unwrap_or(current.day_of_week);
    let new_from = b.valid_from.unwrap_or(current.valid_from);
    let new_to = b.valid_to.or(current.valid_to);
    if let Some(to) = new_to {
        if to < new_from {
            return Err(ApiError::Validation("valid_to_before_valid_from".into()));
        }
    }
    let new_teacher = b.teacher_id.or(current.teacher_id);
    let new_room = b.room_id.or(current.room_id);
    let new_status = b.status.as_deref().unwrap_or(&current.status);
    // NOTE: no "clear teacher/room" path — a present id sets, an absent field
    // keeps. Clearing an assignment is done by cancelling/recreating the slot.
    verify_slot_refs(
        &mut tx,
        tenant,
        b.course_id.or(current.course_id),
        new_teacher,
        new_room,
    )
    .await?;
    // Lock the batch row being written (current row already FOR UPDATE above).
    sqlx::query("SELECT id FROM batches WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(current.batch_id)
        .bind(tenant)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if new_status == "active" {
        check_slot_conflicts(
            &mut tx,
            tenant,
            Some(id),
            current.batch_id,
            new_teacher,
            new_room,
            &ResolvedSlot {
                day_of_week: new_day,
                starts_at: new_starts,
                ends_at: new_ends,
                valid_from: new_from,
                valid_to: new_to,
            },
        )
        .await?;
    }
    let row = sqlx::query_as::<_, SlotRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE timetable_slots SET
            day_of_week = COALESCE($2, day_of_week),
            starts_at = COALESCE($3, starts_at),
            ends_at = COALESCE($4, ends_at),
            course_id = COALESCE($5, course_id),
            subject = COALESCE($6, subject),
            teacher_id = COALESCE($7, teacher_id),
            room_id = COALESCE($8, room_id),
            valid_from = COALESCE($9, valid_from),
            valid_to = COALESCE($10, valid_to),
            status = COALESCE($11, status),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $12
          RETURNING {SLOT_COLS}"
    )))
    .bind(id)
    .bind(b.day_of_week)
    .bind(starts_at)
    .bind(ends_at)
    .bind(b.course_id)
    .bind(b.subject.as_deref())
    .bind(b.teacher_id)
    .bind(b.room_id)
    .bind(b.valid_from)
    .bind(b.valid_to)
    .bind(b.status.as_deref())
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "slot_conflict"))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn delete_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_teach_or_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let res = sqlx::query("DELETE FROM timetable_slots WHERE id = $1 AND tenant_id = $2")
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
// Room bookings
// ============================================================================

#[derive(Debug, sqlx::FromRow)]
struct BookingRow {
    id: Uuid,
    tenant_id: Uuid,
    room_id: Uuid,
    booked_by: Uuid,
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct BookingDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub room_id: Uuid,
    pub booked_by: Uuid,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<BookingRow> for BookingDto {
    fn from(r: BookingRow) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            room_id: r.room_id,
            booked_by: r.booked_by,
            title: r.title,
            starts_at: r.starts_at,
            ends_at: r.ends_at,
            status: r.status,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const BOOKING_COLS: &str =
    "id, tenant_id, room_id, booked_by, title, starts_at, ends_at, status, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateBooking {
    pub room_id: Uuid,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
pub struct PatchBooking {
    pub title: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct BookingListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub room_id: Option<Uuid>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub status: Option<String>,
}

fn validate_booking_status(v: &str) -> Result<(), ApiError> {
    if matches!(v, "booked" | "cancelled") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_booking_status".into()))
    }
}

/// One-off reservations overlap iff an existing `booked` row for the same room
/// satisfies `starts_at < new_end AND ends_at > new_start`.
///
/// Concurrency note: probe locks any conflicting row FOR UPDATE and callers
/// lock the room row being written (`require_active_room` FOR UPDATE). Like
/// slots, full serializability would need an EXCLUDE exclusion constraint on
/// (room_id, tstzrange(starts_at, ends_at)); row locks narrow the race.
async fn check_booking_overlap(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    room_id: Uuid,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    exclude_id: Option<Uuid>,
) -> Result<(), ApiError> {
    let hit: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM room_bookings
          WHERE tenant_id = $1 AND room_id = $2 AND status = 'booked'
            AND starts_at < $3 AND ends_at > $4
            AND ($5::uuid IS NULL OR id <> $5)
          LIMIT 1 FOR UPDATE",
    )
    .bind(tenant)
    .bind(room_id)
    .bind(ends_at)
    .bind(starts_at)
    .bind(exclude_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if hit.is_some() {
        return Err(ApiError::Conflict("room_booking_overlap".into()));
    }
    Ok(())
}

async fn require_active_room(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    room_id: Uuid,
) -> Result<(), ApiError> {
    // Lock the room row being booked so concurrent bookings serialize.
    let active: Option<bool> =
        sqlx::query_scalar("SELECT active FROM rooms WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
            .bind(room_id)
            .bind(tenant)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    match active {
        None => Err(ApiError::Validation("room_not_found".into())),
        Some(false) => Err(ApiError::Validation("room_inactive".into())),
        Some(true) => Ok(()),
    }
}

async fn list_bookings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<BookingListQuery>,
) -> Result<Json<Vec<BookingDto>>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    if let Some(ref st) = q.status {
        validate_booking_status(st)?;
    }
    let (limit, offset) = clamp_pagination(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = sqlx::query_as::<_, BookingRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {BOOKING_COLS} FROM room_bookings
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR room_id = $2)
            AND ($3::timestamptz IS NULL OR ends_at > $3)
            AND ($4::timestamptz IS NULL OR starts_at < $4)
            AND ($5::text IS NULL OR status = $5)
          ORDER BY starts_at, id
          LIMIT $6 OFFSET $7"
    )))
    .bind(tenant)
    .bind(q.room_id)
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

async fn create_booking(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateBooking>,
) -> Result<Json<BookingDto>, ApiError> {
    require_teach_or_admin(&ctx)?;
    let tenant = tenant_of(&ctx)?;
    let title = b.title.trim();
    if title.is_empty() {
        return Err(ApiError::Validation("title_required".into()));
    }
    if b.ends_at <= b.starts_at {
        return Err(ApiError::Validation("ends_at_before_starts_at".into()));
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    require_active_room(&mut tx, tenant, b.room_id).await?;
    check_booking_overlap(&mut tx, tenant, b.room_id, b.starts_at, b.ends_at, None).await?;
    let row = sqlx::query_as::<_, BookingRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO room_bookings (tenant_id, room_id, booked_by, title, starts_at, ends_at)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {BOOKING_COLS}"
    )))
    .bind(tenant)
    .bind(b.room_id)
    .bind(ctx.user_id)
    .bind(title)
    .bind(b.starts_at)
    .bind(b.ends_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "booking_conflict"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn get_booking(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<BookingDto>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = sqlx::query_as::<_, BookingRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {BOOKING_COLS} FROM room_bookings WHERE id = $1 AND tenant_id = $2"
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

async fn patch_booking(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchBooking>,
) -> Result<Json<BookingDto>, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    if let Some(ref v) = b.status {
        validate_booking_status(v)?;
    }
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let current = sqlx::query_as::<_, BookingRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {BOOKING_COLS} FROM room_bookings WHERE id = $1 AND tenant_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or(ApiError::NotFound)?;
    let is_owner = current.booked_by == ctx.user_id;
    if !is_owner && !ctx.can_manage_members() && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    let new_starts = b.starts_at.unwrap_or(current.starts_at);
    let new_ends = b.ends_at.unwrap_or(current.ends_at);
    if new_ends <= new_starts {
        return Err(ApiError::Validation("ends_at_before_starts_at".into()));
    }
    let new_status = b.status.as_deref().unwrap_or(&current.status);
    // Any transition *into* `booked` has to re-probe the room, not just a
    // window edit: reviving a cancelled booking is exactly how a room gets
    // double-booked, and there is no EXCLUDE constraint to catch it.
    if new_status == "booked"
        && (b.starts_at.is_some() || b.ends_at.is_some() || current.status != "booked")
    {
        check_booking_overlap(
            &mut tx,
            tenant,
            current.room_id,
            new_starts,
            new_ends,
            Some(id),
        )
        .await?;
    }
    let row = sqlx::query_as::<_, BookingRow>(sqlx::AssertSqlSafe(format!(
        "UPDATE room_bookings SET
            title = COALESCE($2, title),
            starts_at = COALESCE($3, starts_at),
            ends_at = COALESCE($4, ends_at),
            status = COALESCE($5, status),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $6
          RETURNING {BOOKING_COLS}"
    )))
    .bind(id)
    .bind(b.title.as_deref().map(str::trim))
    .bind(b.starts_at)
    .bind(b.ends_at)
    .bind(b.status.as_deref())
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| map_unique(e, "booking_conflict"))?
    .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row.into()))
}

async fn delete_booking(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    let tenant = require_tenant_member(&ctx)?;
    let mut tx = s
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let owner: Option<Uuid> =
        sqlx::query_scalar("SELECT booked_by FROM room_bookings WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    let owner = owner.ok_or(ApiError::NotFound)?;
    if owner != ctx.user_id && !ctx.can_manage_members() && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    sqlx::query("DELETE FROM room_bookings WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
