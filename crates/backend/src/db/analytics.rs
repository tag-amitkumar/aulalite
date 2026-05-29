// crates/backend/src/db/analytics.rs
//! Read-only analytics aggregations. Each public function opens its own
//! transaction and sets the `app.tenant_id` GUC so the per-table RLS policies
//! apply when the backend connects as the non-superuser `aulalite_app` role
//! (see `migrations/20260517000020_app_role.sql`). All queries are scoped to a
//! single tenant; the caller is responsible for authorization before calling.
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// Tenant-wide counts surfaced on the org-admin analytics overview.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OverviewRow {
    pub courses_total: i64,
    pub courses_published: i64,
    pub members_students: i64,
    pub members_teachers: i64,
    pub members_tas: i64,
    pub members_parents: i64,
    /// live_sessions whose `starts_at` falls within the last 30 days.
    pub sessions_last_30d: i64,
    /// live_sessions with status = 'ended'.
    pub sessions_ended_total: i64,
    /// recordings with processing_status = 'available'.
    pub recordings_available: i64,
    pub assignments_total: i64,
    pub submissions_total: i64,
    /// submissions that have been graded (status = 'graded' / graded_at set).
    pub submissions_graded: i64,
}

/// Compute the tenant-wide overview. One transaction, one query per metric kept
/// small and independent so each COUNT is easy to read and verify. RLS already
/// constrains every table to the active tenant, but we also filter on
/// `tenant_id = $1` defensively.
pub async fn tenant_overview(pool: &PgPool, tenant_id: Uuid) -> sqlx::Result<OverviewRow> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    // A single query with scalar subqueries: keeps the round-trips down while
    // remaining straightforward to read (one labelled subquery per metric).
    let row = sqlx::query_as::<_, OverviewRow>(
        "SELECT
            (SELECT count(*) FROM courses
              WHERE tenant_id = $1) AS courses_total,
            (SELECT count(*) FROM courses
              WHERE tenant_id = $1 AND status = 'published') AS courses_published,
            (SELECT count(*) FROM tenant_memberships
              WHERE tenant_id = $1 AND status = 'active' AND role = 'student') AS members_students,
            (SELECT count(*) FROM tenant_memberships
              WHERE tenant_id = $1 AND status = 'active' AND role = 'teacher') AS members_teachers,
            (SELECT count(*) FROM tenant_memberships
              WHERE tenant_id = $1 AND status = 'active' AND role = 'ta') AS members_tas,
            (SELECT count(*) FROM tenant_memberships
              WHERE tenant_id = $1 AND status = 'active' AND role = 'parent') AS members_parents,
            (SELECT count(*) FROM live_sessions
              WHERE tenant_id = $1 AND starts_at >= now() - interval '30 days') AS sessions_last_30d,
            (SELECT count(*) FROM live_sessions
              WHERE tenant_id = $1 AND status = 'ended') AS sessions_ended_total,
            (SELECT count(*) FROM recordings
              WHERE tenant_id = $1 AND processing_status = 'available') AS recordings_available,
            (SELECT count(*) FROM assignments
              WHERE tenant_id = $1) AS assignments_total,
            (SELECT count(*) FROM submissions
              WHERE tenant_id = $1) AS submissions_total,
            (SELECT count(*) FROM submissions
              WHERE tenant_id = $1 AND status = 'graded') AS submissions_graded",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

/// Course-level rollup metrics.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CourseAnalyticsRow {
    pub course_id: Uuid,
    /// active course_memberships with role = 'student'.
    pub enrolled_students: i64,
    pub sessions_total: i64,
    pub sessions_ended: i64,
    /// distinct attendance.user_id across the course's sessions.
    pub unique_attendees: i64,
    /// AVG(attendance.total_seconds) across the course's sessions, 0 when none.
    pub avg_attendance_seconds: f64,
}

/// Per-assignment submission/grading progress for a course.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AssignmentProgressRow {
    pub assignment_id: Uuid,
    pub title: String,
    pub status: String,
    /// submissions in a non-draft state ('submitted','returned','graded').
    pub submitted_count: i64,
    pub graded_count: i64,
    /// AVG(numeric_grade) over graded submissions, NULL when none graded.
    pub avg_numeric_grade: Option<f64>,
}

/// Compute the course-level rollup. Single tx + GUC; `course_id` is bound and
/// RLS already restricts every joined table to the active tenant.
pub async fn course_analytics(
    pool: &PgPool,
    tenant_id: Uuid,
    course_id: Uuid,
) -> sqlx::Result<CourseAnalyticsRow> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let row = sqlx::query_as::<_, CourseAnalyticsRow>(
        "SELECT
            $1::uuid AS course_id,
            (SELECT count(*) FROM course_memberships
              WHERE course_id = $1 AND status = 'active' AND role = 'student')
                AS enrolled_students,
            (SELECT count(*) FROM live_sessions
              WHERE course_id = $1) AS sessions_total,
            (SELECT count(*) FROM live_sessions
              WHERE course_id = $1 AND status = 'ended') AS sessions_ended,
            (SELECT count(DISTINCT a.user_id)
               FROM attendance a
               JOIN live_sessions s ON s.id = a.session_id
              WHERE s.course_id = $1) AS unique_attendees,
            COALESCE(
                (SELECT AVG(a.total_seconds)::float8
                   FROM attendance a
                   JOIN live_sessions s ON s.id = a.session_id
                  WHERE s.course_id = $1),
                0::float8
            ) AS avg_attendance_seconds",
    )
    .bind(course_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

/// Per-assignment progress rows for a course. LEFT JOIN so assignments with
/// zero submissions still appear (with zero counts / NULL average).
pub async fn assignment_progress(
    pool: &PgPool,
    tenant_id: Uuid,
    course_id: Uuid,
) -> sqlx::Result<Vec<AssignmentProgressRow>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;

    let rows = sqlx::query_as::<_, AssignmentProgressRow>(
        "SELECT
            a.id AS assignment_id,
            a.title,
            a.status::text AS status,
            count(*) FILTER (
                WHERE sub.status IN ('submitted','returned','graded')
            ) AS submitted_count,
            count(*) FILTER (WHERE sub.status = 'graded') AS graded_count,
            AVG(sub.numeric_grade) FILTER (
                WHERE sub.status = 'graded' AND sub.numeric_grade IS NOT NULL
            )::float8 AS avg_numeric_grade
           FROM assignments a
           LEFT JOIN submissions sub ON sub.assignment_id = a.id
          WHERE a.course_id = $1
          GROUP BY a.id, a.title, a.status, a.created_at
          ORDER BY a.created_at ASC",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(rows)
}
