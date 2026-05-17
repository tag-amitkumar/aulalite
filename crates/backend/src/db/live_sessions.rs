// crates/backend/src/db/live_sessions.rs
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LiveSessionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub series_id: Uuid,
    pub occurrence_index: i32,
    pub title: String,
    pub status: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub actual_started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub actual_ended_at: Option<chrono::DateTime<chrono::Utc>>,
    pub primary_teacher_id: Uuid,
    pub mode: String,
    pub recording_enabled: bool,
    pub main_path: Option<String>,
    pub hls_fallback_enabled: bool,
    pub diverged: bool,
    pub screen_path: Option<String>,
    pub transport_mode: String,
    pub publish_nonce: Option<String>,
    pub publish_nonce_expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SeriesRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub frequency: String,
    pub byweekday: Option<Vec<String>>,
    pub end_kind: String,
    pub occurrence_count: Option<i32>,
    pub end_until: Option<chrono::DateTime<chrono::Utc>>,
    pub primary_teacher_id: Uuid,
    pub recording_enabled: Option<bool>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OccurrenceRow {
    pub id: Uuid,
    pub series_id: Uuid,
    pub course_id: Uuid,
    pub occurrence_index: i32,
    pub title: String,
    pub status: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub primary_teacher_id: Uuid,
    pub recording_enabled: bool,
    pub diverged: bool,
}

pub async fn insert_series(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    title: &str,
    starts_at: chrono::DateTime<chrono::Utc>,
    duration_minutes: i32,
    frequency: &str,
    byweekday: Option<&[String]>,
    end_kind: &str,
    occurrence_count: Option<i32>,
    end_until: Option<chrono::DateTime<chrono::Utc>>,
    primary_teacher_id: Uuid,
    recording_enabled: Option<bool>,
    transport_mode: &str,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO live_session_series
            (tenant_id, course_id, title, starts_at, duration_minutes,
             frequency, byweekday, end_kind, occurrence_count, end_until,
             primary_teacher_id, recording_enabled, transport_mode)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) RETURNING id",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(title)
    .bind(starts_at)
    .bind(duration_minutes)
    .bind(frequency)
    .bind(byweekday)
    .bind(end_kind)
    .bind(occurrence_count)
    .bind(end_until)
    .bind(primary_teacher_id)
    .bind(recording_enabled)
    .bind(transport_mode)
    .fetch_one(&mut **tx)
    .await
}

pub async fn insert_occurrence(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    series_id: Uuid,
    occurrence_index: i32,
    title: &str,
    starts_at: chrono::DateTime<chrono::Utc>,
    duration_minutes: i32,
    primary_teacher_id: Uuid,
    recording_enabled: bool,
    transport_mode: &str,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO live_sessions
            (tenant_id, course_id, series_id, occurrence_index, title,
             starts_at, duration_minutes, primary_teacher_id, recording_enabled,
             transport_mode)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(series_id)
    .bind(occurrence_index)
    .bind(title)
    .bind(starts_at)
    .bind(duration_minutes)
    .bind(primary_teacher_id)
    .bind(recording_enabled)
    .bind(transport_mode)
    .fetch_one(&mut **tx)
    .await
}

pub async fn fetch_series(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<SeriesRow>> {
    sqlx::query_as::<_, SeriesRow>(
        "SELECT id, tenant_id, course_id, title, starts_at, duration_minutes,
                frequency, byweekday, end_kind, occurrence_count, end_until,
                primary_teacher_id, recording_enabled
           FROM live_session_series WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list_occurrences_for_series(
    pool: &PgPool,
    series_id: Uuid,
) -> sqlx::Result<Vec<OccurrenceRow>> {
    sqlx::query_as::<_, OccurrenceRow>(
        "SELECT id, series_id, course_id, occurrence_index, title, status,
                starts_at, duration_minutes, primary_teacher_id, recording_enabled,
                diverged
           FROM live_sessions WHERE series_id = $1 ORDER BY occurrence_index",
    )
    .bind(series_id)
    .fetch_all(pool)
    .await
}

pub async fn delete_series(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM live_session_series WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
        > 0)
}

pub async fn patch_occurrence(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    starts_at: Option<chrono::DateTime<chrono::Utc>>,
    duration_minutes: Option<i32>,
    title: Option<&str>,
    status: Option<&str>,
    diverged: bool,
) -> sqlx::Result<Option<OccurrenceRow>> {
    sqlx::query_as::<_, OccurrenceRow>(
        "UPDATE live_sessions SET
            starts_at = COALESCE($2, starts_at),
            duration_minutes = COALESCE($3, duration_minutes),
            title = COALESCE($4, title),
            status = COALESCE($5, status),
            diverged = diverged OR $6,
            updated_at = now()
          WHERE id = $1
        RETURNING id, series_id, course_id, occurrence_index, title, status,
                  starts_at, duration_minutes, primary_teacher_id,
                  recording_enabled, diverged",
    )
    .bind(id)
    .bind(starts_at)
    .bind(duration_minutes)
    .bind(title)
    .bind(status)
    .bind(diverged)
    .fetch_optional(&mut **tx)
    .await
}

use sha2::{Digest, Sha256};

/// Hash of a publish nonce, stored at-rest. Plaintext is never persisted.
pub fn hash_nonce(plaintext: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(plaintext.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Atomically transitions a session from `scheduled` → `live`, populates
/// `actual_started_at`, paths, and the publish nonce hash. Returns `None` if
/// the session is not in a valid state for the transition.
pub async fn go_live(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    main_path: &str,
    screen_path: Option<&str>,
    publish_nonce_hash: &str,
    publish_nonce_expires_at: chrono::DateTime<chrono::Utc>,
) -> sqlx::Result<Option<LiveSessionRow>> {
    sqlx::query_as::<_, LiveSessionRow>(
        "UPDATE live_sessions
            SET status = 'live',
                actual_started_at = COALESCE(actual_started_at, now()),
                main_path = $2,
                screen_path = $3,
                publish_nonce = $4,
                publish_nonce_expires_at = $5
          WHERE id = $1
            AND status IN ('scheduled', 'live')
        RETURNING id, tenant_id, course_id, series_id, occurrence_index, title,
                  status, starts_at, duration_minutes, actual_started_at,
                  actual_ended_at, primary_teacher_id, mode, recording_enabled,
                  main_path, hls_fallback_enabled, diverged,
                  screen_path, transport_mode,
                  publish_nonce, publish_nonce_expires_at",
    )
    .bind(id)
    .bind(main_path)
    .bind(screen_path)
    .bind(publish_nonce_hash)
    .bind(publish_nonce_expires_at)
    .fetch_optional(&mut **tx)
    .await
}

/// Atomically transitions a session from `live` → `ended` (idempotent — if
/// already `ended`, returns the row without modification). Returns `None` if
/// the session doesn't exist or is in a terminal state other than `ended`.
pub async fn end_class(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> sqlx::Result<Option<LiveSessionRow>> {
    sqlx::query_as::<_, LiveSessionRow>(
        "UPDATE live_sessions
            SET status = 'ended',
                actual_ended_at = COALESCE(actual_ended_at, now()),
                publish_nonce = NULL,
                publish_nonce_expires_at = NULL
          WHERE id = $1
            AND status IN ('live', 'ended')
        RETURNING id, tenant_id, course_id, series_id, occurrence_index, title,
                  status, starts_at, duration_minutes, actual_started_at,
                  actual_ended_at, primary_teacher_id, mode, recording_enabled,
                  main_path, hls_fallback_enabled, diverged,
                  screen_path, transport_mode,
                  publish_nonce, publish_nonce_expires_at",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
}

/// Ends all `live` sessions whose `actual_started_at + duration_minutes + 30min`
/// is in the past. Returns `(id, tenant_id)` tuples for ended sessions, so
/// callers can emit audit events.
pub async fn sweep_auto_end(pool: &PgPool) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE live_sessions
            SET status = 'ended',
                actual_ended_at = now(),
                publish_nonce = NULL,
                publish_nonce_expires_at = NULL
          WHERE status = 'live'
            AND actual_started_at IS NOT NULL
            AND actual_started_at + (duration_minutes + 30) * interval '1 minute' < now()
        RETURNING id, tenant_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Joins `live_sessions` with `courses` to provide everything the join
/// handler needs: session row + course slug + course title.
#[derive(Debug, sqlx::FromRow)]
pub struct LiveSessionForJoin {
    // session fields
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub status: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub actual_started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub actual_ended_at: Option<chrono::DateTime<chrono::Utc>>,
    pub main_path: Option<String>,
    pub screen_path: Option<String>,
    pub transport_mode: String,
    pub primary_teacher_id: Option<Uuid>,
    pub title: String,
    // course fields (for the lobby UI)
    pub course_slug: String,
    pub course_title: String,
}

pub async fn load_for_join(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<LiveSessionForJoin>> {
    sqlx::query_as::<_, LiveSessionForJoin>(
        "SELECT s.id, s.tenant_id, s.course_id, s.status, s.starts_at,
                s.duration_minutes, s.actual_started_at, s.actual_ended_at,
                s.main_path, s.screen_path, s.transport_mode,
                s.primary_teacher_id, s.title,
                c.slug AS course_slug, c.title AS course_title
           FROM live_sessions s
           JOIN courses c ON c.id = s.course_id
          WHERE s.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Returns the currently-live session for a course, if any. Used by the
/// start-now conflict check and the active-session read endpoint.
///
/// Returned fields are the minimum needed for the 409 / banner UI:
/// `id`, `title`, `starts_at` (the scheduled start), `actual_started_at`
/// (when it went live — may equal starts_at for ad-hoc sessions), and
/// `transport_mode`.
#[derive(Debug, sqlx::FromRow, Clone)]
pub struct ActiveSessionRow {
    pub id: Uuid,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub actual_started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub transport_mode: String,
}

pub async fn find_live_for_course(
    pool: &PgPool,
    course_id: Uuid,
) -> sqlx::Result<Option<ActiveSessionRow>> {
    sqlx::query_as::<_, ActiveSessionRow>(
        "SELECT id, title, starts_at, actual_started_at, transport_mode
           FROM live_sessions
          WHERE course_id = $1
            AND status = 'live'
          LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Atomically validates and consumes a publish nonce. Returns `Some(row)`
/// if the candidate matches the stored hash AND has not expired AND the
/// session is in a publishable state. The nonce is NULL'd in the same
/// statement, so a second call with the same candidate fails.
pub async fn consume_publish_nonce(
    pool: &PgPool,
    session_id: Uuid,
    candidate_hash: &str,
) -> sqlx::Result<Option<LiveSessionRow>> {
    sqlx::query_as::<_, LiveSessionRow>(
        "UPDATE live_sessions
            SET publish_nonce = NULL
          WHERE id = $1
            AND publish_nonce = $2
            AND publish_nonce_expires_at IS NOT NULL
            AND publish_nonce_expires_at > now()
            AND status IN ('scheduled', 'live')
        RETURNING id, tenant_id, course_id, series_id, occurrence_index, title,
                  status, starts_at, duration_minutes, actual_started_at,
                  actual_ended_at, primary_teacher_id, mode, recording_enabled,
                  main_path, hls_fallback_enabled, diverged,
                  screen_path, transport_mode,
                  publish_nonce, publish_nonce_expires_at",
    )
    .bind(session_id)
    .bind(candidate_hash)
    .fetch_optional(pool)
    .await
}
