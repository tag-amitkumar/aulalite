//! Lesson completion queries (learning-suite Cycle 2). All callers run
//! inside a `begin_with_context` transaction so the RLS GUCs apply.

use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

/// True when the lesson exists and belongs to the course (path sanity check
/// before writing a completion).
pub async fn lesson_in_course(
    conn: &mut PgConnection,
    course_id: Uuid,
    lesson_id: Uuid,
) -> sqlx::Result<bool> {
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM lessons WHERE id = $1 AND course_id = $2")
            .bind(lesson_id)
            .bind(course_id)
            .fetch_one(conn)
            .await?;
    Ok(count > 0)
}

/// Idempotent mark-complete. Returns `true` when a new completion was
/// recorded, `false` when it already existed.
pub async fn mark_complete(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    lesson_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "INSERT INTO lesson_completions (tenant_id, course_id, lesson_id, user_id) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (lesson_id, user_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(lesson_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Undo a completion. Returns `true` when a row was removed.
pub async fn unmark_complete(
    tx: &mut Transaction<'_, Postgres>,
    lesson_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM lesson_completions WHERE lesson_id = $1 AND user_id = $2")
        .bind(lesson_id)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Completed lesson ids for one user in one course.
pub async fn completed_lesson_ids(
    conn: &mut PgConnection,
    course_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT lesson_id FROM lesson_completions WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(conn)
    .await
}

/// Total lesson count for a course.
pub async fn lesson_count(conn: &mut PgConnection, course_id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM lessons WHERE course_id = $1")
        .bind(course_id)
        .fetch_one(conn)
        .await
}

/// The user's resume point: the first lesson (module order, then lesson
/// order) without a completion. `None` when everything is complete or the
/// course has no lessons.
pub async fn first_incomplete_lesson(
    conn: &mut PgConnection,
    course_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<(Uuid, String)>> {
    sqlx::query_as(
        "SELECT l.id, l.title FROM lessons l \
         JOIN modules m ON m.id = l.module_id \
         WHERE l.course_id = $1 AND NOT EXISTS ( \
             SELECT 1 FROM lesson_completions lc \
             WHERE lc.lesson_id = l.id AND lc.user_id = $2) \
         ORDER BY m.sort_order, l.sort_order LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

/// One course row of `GET /v1/me/progress`.
///
/// `total`/`completed` already fold published module-attached quizzes into
/// the lesson counts — the same item definition the single-course progress
/// screen uses — and `resume_*` is the first incomplete lesson.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MyCourseProgressRow {
    pub course_id: Uuid,
    pub slug: String,
    pub title: String,
    pub total: i64,
    pub completed: i64,
    pub last_activity: Option<chrono::DateTime<chrono::Utc>>,
    pub resume_lesson_id: Option<Uuid>,
    pub resume_lesson_title: Option<String>,
}

/// Per-course progress rows for every published course the user is an
/// active student of.
///
/// Lesson counts, published module-quiz counts and the resume point are all
/// resolved in this one statement via `LEFT JOIN LATERAL`: the handler used
/// to issue three extra round trips per enrolled course.
pub async fn my_course_progress(
    conn: &mut PgConnection,
    user_id: Uuid,
    tenant_id: Uuid,
) -> sqlx::Result<Vec<MyCourseProgressRow>> {
    sqlx::query_as(
        "SELECT c.id AS course_id, c.slug, c.title, \
                p.lesson_total + qz.quiz_total AS total, \
                p.lesson_completed + qz.quiz_completed AS completed, \
                p.last_activity, \
                r.lesson_id AS resume_lesson_id, \
                r.lesson_title AS resume_lesson_title \
         FROM course_memberships cm \
         JOIN courses c ON c.id = cm.course_id \
         LEFT JOIN LATERAL ( \
              SELECT count(l.id) AS lesson_total, \
                     count(lc.lesson_id) AS lesson_completed, \
                     max(lc.completed_at) AS last_activity \
                FROM lessons l \
                LEFT JOIN lesson_completions lc \
                       ON lc.lesson_id = l.id AND lc.user_id = cm.user_id \
               WHERE l.course_id = c.id \
         ) p ON TRUE \
         LEFT JOIN LATERAL ( \
              SELECT count(DISTINCT q.id) AS quiz_total, \
                     count(DISTINCT qa.quiz_id) AS quiz_completed \
                FROM quizzes q \
                LEFT JOIN quiz_attempts qa \
                       ON qa.quiz_id = q.id AND qa.user_id = cm.user_id \
                      AND qa.submitted_at IS NOT NULL \
               WHERE q.course_id = c.id AND q.module_id IS NOT NULL \
                 AND q.status = 'published' \
         ) qz ON TRUE \
         LEFT JOIN LATERAL ( \
              SELECT l.id AS lesson_id, l.title AS lesson_title \
                FROM lessons l \
                JOIN modules m ON m.id = l.module_id \
               WHERE l.course_id = c.id AND NOT EXISTS ( \
                     SELECT 1 FROM lesson_completions lc \
                      WHERE lc.lesson_id = l.id AND lc.user_id = cm.user_id) \
               ORDER BY m.sort_order, l.sort_order LIMIT 1 \
         ) r ON TRUE \
         WHERE cm.user_id = $1 AND cm.tenant_id = $2 \
           AND cm.status = 'active' AND cm.role = 'student' \
           AND c.status = 'published' \
         ORDER BY p.last_activity DESC NULLS LAST, c.title",
    )
    .bind(user_id)
    .bind(tenant_id)
    .fetch_all(conn)
    .await
}

/// Teacher view: per-student completion counts for a course:
/// (user_id, display_name, email, completed_lessons, completed_module_quizzes).
///
/// The quiz count repeats the definition of
/// `db::quizzes::completed_module_quiz_count` (a published module-attached
/// quiz with at least one submitted attempt) so the roster rollup counts the
/// same items as the student's own progress screen instead of lessons only.
pub async fn course_student_progress(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, Option<String>, String, i64, i64)>> {
    sqlx::query_as(
        "SELECT cm.user_id, u.display_name, u.email::text, \
                count(lc.lesson_id) AS completed, \
                COALESCE(mq.quiz_completed, 0) AS quiz_completed \
         FROM course_memberships cm \
         JOIN users u ON u.id = cm.user_id \
         LEFT JOIN lesson_completions lc \
             ON lc.user_id = cm.user_id AND lc.course_id = cm.course_id \
         LEFT JOIN ( \
              SELECT qa.user_id, count(DISTINCT q.id) AS quiz_completed \
                FROM quizzes q \
                JOIN quiz_attempts qa ON qa.quiz_id = q.id \
               WHERE q.course_id = $1 AND q.module_id IS NOT NULL \
                 AND q.status = 'published' AND qa.submitted_at IS NOT NULL \
               GROUP BY qa.user_id \
         ) mq ON mq.user_id = cm.user_id \
         WHERE cm.course_id = $1 AND cm.role = 'student' AND cm.status = 'active' \
         GROUP BY cm.user_id, u.display_name, u.email, mq.quiz_completed \
         ORDER BY u.display_name NULLS LAST, u.email",
    )
    .bind(course_id)
    .fetch_all(conn)
    .await
}
