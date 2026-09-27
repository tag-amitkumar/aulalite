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
    /// Authoritative auto-end deadline. `None` means this session never
    /// auto-ends — the tenant had `live_auto_end_enabled = false` when it went
    /// live — and the sweep must leave it alone.
    pub auto_end_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Total minutes granted through `POST /v1/sessions/{id}/extend`, capped at
    /// [`MAX_EXTENSION_MINUTES`].
    pub extended_minutes: i32,
}

/// Total minutes a single session may be extended by, summed across every
/// `POST /v1/sessions/{id}/extend`. Mirrors the
/// `live_sessions_extended_minutes_check` CHECK constraint, so a runaway
/// extend surfaces as an application 422 rather than a Postgres 500.
pub const MAX_EXTENSION_MINUTES: i32 = 480;

/// Extension head-room left for a session that has already been extended by
/// `extended_minutes`. Never negative, even for a row that somehow sits above
/// the cap.
pub fn remaining_extension_minutes(extended_minutes: i32) -> i32 {
    MAX_EXTENSION_MINUTES
        .saturating_sub(extended_minutes)
        .max(0)
}

/// Outcome of [`extend_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtendOutcome {
    /// The extension was applied. `auto_end_at` stays `None` for a session the
    /// tenant policy never auto-ends: extending it is a no-op on the deadline
    /// and the client keeps rendering no countdown.
    Extended {
        auto_end_at: Option<chrono::DateTime<chrono::Utc>>,
        extended_minutes: i32,
    },
    /// The request would push the session past [`MAX_EXTENSION_MINUTES`].
    /// Nothing was written; `extended_minutes` is what the session already had.
    CapExceeded { extended_minutes: i32 },
    /// The session is not `live` (still scheduled, already ended, or
    /// cancelled). Nothing was written.
    NotLive { status: String },
    /// `minutes` was not positive. Nothing was written and no query ran. The
    /// handler rejects this first with a 422; the variant exists so a future
    /// caller that forgets cannot quietly drag the deadline backwards.
    InvalidMinutes,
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
    pub transport_mode: String,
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

pub async fn fetch_series<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<SeriesRow>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, SeriesRow>(
        "SELECT id, tenant_id, course_id, title, starts_at, duration_minutes,
                frequency, byweekday, end_kind, occurrence_count, end_until,
                primary_teacher_id, recording_enabled, transport_mode
           FROM live_session_series WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(executor)
    .await
}

pub async fn list_occurrences_for_series<'e, E>(
    executor: E,
    series_id: Uuid,
) -> sqlx::Result<Vec<OccurrenceRow>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, OccurrenceRow>(
        "SELECT id, series_id, course_id, occurrence_index, title, status,
                starts_at, duration_minutes, primary_teacher_id, recording_enabled,
                diverged
           FROM live_sessions WHERE series_id = $1 ORDER BY occurrence_index",
    )
    .bind(series_id)
    .fetch_all(executor)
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
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Atomically transitions a session from `scheduled` → `live` and populates
/// `actual_started_at`, paths, and the publish nonce hash. Returns `None` if
/// the session is not in a valid state for the transition.
///
/// `auto_end_at` is always set to NULL: a live class has no maximum duration
/// and ends only when a teacher ends it. `sweep_auto_end` matches exclusively
/// on `auto_end_at IS NOT NULL`, and `sweep_end_warnings` does the same, so
/// never stamping a deadline leaves both permanently inert without either of
/// them needing to know about the policy.
///
/// The tenant columns `live_auto_end_enabled` / `live_auto_end_grace_minutes`
/// are retained for schema compatibility but no longer consulted here; see
/// migration `20260917000009_live_classes_never_auto_end`.
///
/// Re-POSTing go-live for an already-live room only rotates its publisher
/// credential and likewise leaves the room without a deadline.
pub async fn go_live(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    main_path: &str,
    screen_path: Option<&str>,
    publish_nonce_hash: &str,
    publish_nonce_expires_at: chrono::DateTime<chrono::Utc>,
) -> sqlx::Result<Option<LiveSessionRow>> {
    sqlx::query_as::<_, LiveSessionRow>(
        "UPDATE live_sessions s
            SET status = 'live',
                actual_started_at = COALESCE(s.actual_started_at, now()),
                main_path = $2,
                screen_path = $3,
                publish_nonce = $4,
                publish_nonce_expires_at = $5,
                -- Live classes never auto-end. auto_end_at is the sole
                -- authority for both sweep_auto_end and the join window, and
                -- NULL there means the class runs until someone ends it, so
                -- refusing to stamp it here is what makes the guarantee
                -- structural rather than a per-tenant setting to flip back on.
                auto_end_at = NULL,
                end_warning_sent_at = NULL
           FROM tenants t
          WHERE s.id = $1
            AND t.id = s.tenant_id
            AND s.status IN ('scheduled', 'live')
        RETURNING s.id, s.tenant_id, s.course_id, s.series_id, s.occurrence_index,
                  s.title, s.status, s.starts_at, s.duration_minutes,
                  s.actual_started_at, s.actual_ended_at, s.primary_teacher_id,
                  s.mode, s.recording_enabled, s.main_path,
                  s.hls_fallback_enabled, s.diverged, s.screen_path,
                  s.transport_mode, s.publish_nonce, s.publish_nonce_expires_at,
                  s.auto_end_at, s.extended_minutes",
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
                  publish_nonce, publish_nonce_expires_at,
                  auto_end_at, extended_minutes",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
}

/// Ends every `live` session whose auto-end deadline has passed. Returns
/// `(id, tenant_id)` tuples for ended sessions, so callers can emit audit
/// events and reconcile attendance.
///
/// The deadline is now a column (`auto_end_at`, stamped at go-live from the
/// tenant policy and pushed forward by [`extend_session`]) instead of the old
/// hardcoded `actual_started_at + duration + 30min` rule. A NULL `auto_end_at`
/// means "never auto-end" and is skipped — that is how a tenant with
/// `live_auto_end_enabled = false` opts out.
pub async fn sweep_auto_end(pool: &PgPool) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    // Cross-tenant system sweep: elevate via app.system so the live_sessions RLS
    // policies permit the UPDATE under the non-bypass aulalite_app role.
    let mut tx = crate::db::begin_system_context(pool).await?;
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE live_sessions
            SET status = 'ended',
                actual_ended_at = now(),
                publish_nonce = NULL,
                publish_nonce_expires_at = NULL
          WHERE status = 'live'
            AND auto_end_at IS NOT NULL
            AND auto_end_at < now()
        RETURNING id, tenant_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Claims the live sessions that have entered their tenant's "ending soon"
/// window and have not been warned yet, stamping `end_warning_sent_at` in the
/// SAME statement that selects them. Returns `(session_id, tenant_id,
/// auto_end_at)` so the caller can publish
/// [`crate::services::live_room::BrokerEvent::SessionEndingSoon`].
///
/// Stamping and selecting together is what makes the warning exactly-once:
/// two sweeps that overlap (a slow tick, or two replicas) cannot both claim the
/// same row, because the second one's `end_warning_sent_at IS NULL` predicate
/// no longer matches. It also means a publish failure loses that session's
/// warning rather than replaying it every tick — the deliberate trade, since a
/// repeated warning every 60 seconds is worse than a missed one.
///
/// Tenants with `live_end_warning_minutes = 0` have warnings turned off and are
/// skipped entirely. Sessions already past their deadline are skipped too:
/// `sweep_auto_end` is about to end them, and "ending in 0 seconds" is noise.
pub async fn sweep_end_warnings(
    pool: &PgPool,
) -> sqlx::Result<Vec<(Uuid, Uuid, chrono::DateTime<chrono::Utc>)>> {
    // Same cross-tenant elevation as `sweep_auto_end`; `tenants` is readable
    // under app.system via the `system_context_select` policy.
    let mut tx = crate::db::begin_system_context(pool).await?;
    let rows: Vec<(Uuid, Uuid, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "UPDATE live_sessions s
            SET end_warning_sent_at = now()
           FROM tenants t
          WHERE t.id = s.tenant_id
            AND s.status = 'live'
            AND s.auto_end_at IS NOT NULL
            AND s.end_warning_sent_at IS NULL
            AND t.live_end_warning_minutes > 0
            AND s.auto_end_at > now()
            AND s.auto_end_at <= now()
                                + (t.live_end_warning_minutes * interval '1 minute')
        RETURNING s.id, s.tenant_id, s.auto_end_at",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Pushes a live session's auto-end deadline forward by `minutes`, adds the
/// same number to `extended_minutes`, and clears `end_warning_sent_at` so the
/// next approach to the (new) deadline warns again.
///
/// All of it happens in one statement, under a `FOR UPDATE` on the session row,
/// so two teachers hitting "extend" at once cannot both read the same
/// `extended_minutes` and jointly blow past [`MAX_EXTENSION_MINUTES`].
///
/// Returns `None` when no such session exists. Otherwise the [`ExtendOutcome`]
/// says whether the extension was applied, refused for the cap, or refused
/// because the session is not live — all three leave the row untouched in the
/// refusal cases.
///
/// A session with `auto_end_at IS NULL` (tenant auto-end disabled) keeps a NULL
/// deadline: extending something that never ends must not invent an end for it.
/// The extension is still recorded in `extended_minutes`.
///
/// The deadline is measured from `GREATEST(auto_end_at, now())`, so a teacher
/// who extends in the last seconds before the sweep runs gets the full
/// `minutes` they asked for rather than `minutes` minus however late they were.
pub async fn extend_session(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    minutes: i32,
) -> sqlx::Result<Option<ExtendOutcome>> {
    if minutes <= 0 {
        return Ok(Some(ExtendOutcome::InvalidMinutes));
    }

    #[derive(sqlx::FromRow)]
    struct ExtendRow {
        status: String,
        applied: bool,
        extended_minutes: i32,
        auto_end_at: Option<chrono::DateTime<chrono::Utc>>,
    }

    let row = sqlx::query_as::<_, ExtendRow>(
        "WITH locked AS (
             SELECT id, status, extended_minutes
               FROM live_sessions
              WHERE id = $1
                FOR UPDATE
         ),
         extended AS (
             UPDATE live_sessions s
                SET auto_end_at = CASE
                        WHEN s.auto_end_at IS NULL THEN NULL
                        ELSE GREATEST(s.auto_end_at, now())
                             + ($2::int * interval '1 minute')
                    END,
                    extended_minutes = l.extended_minutes + $2::int,
                    end_warning_sent_at = NULL
               FROM locked l
              WHERE s.id = l.id
                AND l.status = 'live'
                AND l.extended_minutes::bigint + $2::bigint <= $3::bigint
             RETURNING s.auto_end_at AS auto_end_at,
                       s.extended_minutes AS extended_minutes
         )
         SELECT l.status AS status,
                EXISTS (SELECT 1 FROM extended) AS applied,
                COALESCE((SELECT e.extended_minutes FROM extended e),
                         l.extended_minutes) AS extended_minutes,
                (SELECT e.auto_end_at FROM extended e) AS auto_end_at
           FROM locked l",
    )
    .bind(id)
    .bind(minutes)
    .bind(MAX_EXTENSION_MINUTES)
    .fetch_optional(&mut **tx)
    .await?;

    Ok(row.map(|r| {
        if r.applied {
            ExtendOutcome::Extended {
                auto_end_at: r.auto_end_at,
                extended_minutes: r.extended_minutes,
            }
        } else if r.status == "live" {
            ExtendOutcome::CapExceeded {
                extended_minutes: r.extended_minutes,
            }
        } else {
            ExtendOutcome::NotLive { status: r.status }
        }
    }))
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
    pub recording_enabled: bool,
    pub primary_teacher_id: Option<Uuid>,
    pub title: String,
    /// Authoritative auto-end deadline, so the join/detail response can seed a
    /// countdown without a second round trip. `None` = never auto-ends.
    pub auto_end_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Minutes already granted by `POST /v1/sessions/{id}/extend`.
    pub extended_minutes: i32,
    /// Whether this session may fall back to HLS when WebRTC cannot connect.
    pub hls_fallback_enabled: bool,
    // course fields (for the lobby UI)
    pub course_slug: String,
    pub course_title: String,
}

/// Convenience wrapper: load a live session for join under a fresh tx with
/// `app.user_id` + `app.tenant_id` set, then commit. Use this from handlers
/// that just need the session row for tenancy/permission validation.
pub async fn load_for_join_with_context(
    pool: &PgPool,
    user_id: Uuid,
    tenant_id: Option<Uuid>,
    id: Uuid,
) -> sqlx::Result<Option<LiveSessionForJoin>> {
    let mut tx = crate::db::begin_with_context(pool, user_id, tenant_id).await?;
    let row = load_for_join(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn load_for_join<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<LiveSessionForJoin>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, LiveSessionForJoin>(
        "SELECT s.id, s.tenant_id, s.course_id, s.status, s.starts_at,
                s.duration_minutes, s.actual_started_at, s.actual_ended_at,
                s.main_path, s.screen_path, s.transport_mode,
                s.recording_enabled, s.primary_teacher_id, s.title,
                s.auto_end_at, s.extended_minutes,
                s.hls_fallback_enabled,
                c.slug AS course_slug, c.title AS course_title
           FROM live_sessions s
           JOIN courses c ON c.id = s.course_id
          WHERE s.id = $1",
    )
    .bind(id)
    .fetch_optional(executor)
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

/// Convenience wrapper of `find_live_for_course` with RLS GUCs preset.
pub async fn find_live_for_course_with_context(
    pool: &PgPool,
    user_id: Uuid,
    tenant_id: Option<Uuid>,
    course_id: Uuid,
) -> sqlx::Result<Option<ActiveSessionRow>> {
    let mut tx = crate::db::begin_with_context(pool, user_id, tenant_id).await?;
    let row = find_live_for_course(&mut *tx, course_id).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn find_live_for_course<'e, E>(
    executor: E,
    course_id: Uuid,
) -> sqlx::Result<Option<ActiveSessionRow>>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as::<_, ActiveSessionRow>(
        "SELECT id, title, starts_at, actual_started_at, transport_mode
           FROM live_sessions
          WHERE course_id = $1
            AND status = 'live'
          LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(executor)
    .await
}

/// Row shape for the "what is this user already running?" lookup. Carries
/// enough fields to build a self-service banner ("you have a live session
/// in course X — end it before starting another").
#[derive(Debug, sqlx::FromRow, Clone, Serialize)]
pub struct UserActiveSessionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub actual_started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub transport_mode: String,
}

/// Returns the user's currently-live session within the caller's tenant
/// context, if any. Used by the start-now preflight to surface a friendly
/// 409 ("you already have a session live in course X"). Cross-tenant
/// hits are caught by the `live_sessions_one_live_per_user` partial
/// unique index — see the constraint-violation branch in
/// `handlers/live_sessions.rs::start_now_inner`.
pub async fn find_live_for_user_with_context(
    pool: &PgPool,
    user_id: Uuid,
    tenant_id: Option<Uuid>,
) -> sqlx::Result<Option<UserActiveSessionRow>> {
    let mut tx = crate::db::begin_with_context(pool, user_id, tenant_id).await?;
    let row = sqlx::query_as::<_, UserActiveSessionRow>(
        "SELECT id, tenant_id, course_id, title, starts_at, actual_started_at, transport_mode
           FROM live_sessions
          WHERE primary_teacher_id = $1
            AND status = 'live'
          LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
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
    // MediaMTX calls this server-to-server, outside a user request, so there is
    // no tenant GUC to satisfy `live_sessions` RLS. Elevate only this
    // transaction through the tightly-scoped system UPDATE policy; possession
    // of the one-time nonce remains the authorization boundary.
    let mut tx = crate::db::begin_system_context(pool).await?;
    let row = sqlx::query_as::<_, LiveSessionRow>(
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
                  publish_nonce, publish_nonce_expires_at,
                  auto_end_at, extended_minutes",
    )
    .bind(session_id)
    .bind(candidate_hash)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::{remaining_extension_minutes, ExtendOutcome, MAX_EXTENSION_MINUTES};

    #[test]
    fn extension_cap_matches_the_check_constraint() {
        // `live_sessions_extended_minutes_check` is `BETWEEN 0 AND 480`. If the
        // two ever drift, a legal-looking extend becomes a 500 from Postgres
        // instead of a 422 from the handler.
        assert_eq!(MAX_EXTENSION_MINUTES, 480);
    }

    #[test]
    fn remaining_extension_minutes_counts_down_from_the_cap() {
        assert_eq!(remaining_extension_minutes(0), 480);
        assert_eq!(remaining_extension_minutes(15), 465);
        assert_eq!(remaining_extension_minutes(479), 1);
        assert_eq!(remaining_extension_minutes(480), 0);
    }

    #[test]
    fn remaining_extension_minutes_never_goes_negative() {
        // A row above the cap should read as "no head-room", not as a negative
        // budget the handler would then compare against.
        assert_eq!(remaining_extension_minutes(481), 0);
        assert_eq!(remaining_extension_minutes(i32::MAX), 0);
    }

    #[test]
    fn extend_outcome_distinguishes_no_deadline_from_a_stamped_one() {
        // A tenant with auto-end disabled keeps a NULL deadline even after an
        // extend; the client must render "no countdown", not "ends now".
        let no_deadline = ExtendOutcome::Extended {
            auto_end_at: None,
            extended_minutes: 15,
        };
        assert_ne!(
            no_deadline,
            ExtendOutcome::Extended {
                auto_end_at: Some(chrono::Utc::now()),
                extended_minutes: 15,
            }
        );
        assert!(matches!(
            no_deadline,
            ExtendOutcome::Extended {
                auto_end_at: None,
                ..
            }
        ));
    }
}
