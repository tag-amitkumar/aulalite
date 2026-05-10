// crates/backend/src/db/submissions.rs
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::types::BigDecimal;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow, Clone)]
pub struct SubmissionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub assignment_id: Uuid,
    pub course_id: Uuid,
    pub student_user_id: Uuid,
    pub status: String,
    pub text_answer: Option<String>,
    pub attachment_asset_ids: Vec<Uuid>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub is_late: bool,
    pub numeric_grade: Option<BigDecimal>,
    pub letter_grade: Option<String>,
    pub passed: Option<bool>,
    pub student_visible_feedback: Option<String>,
    pub teacher_only_notes: Option<String>,
    pub graded_by_user_id: Option<Uuid>,
    pub graded_at: Option<DateTime<Utc>>,
    pub released_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub async fn upsert_for_student(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    assignment_id: Uuid,
    course_id: Uuid,
    student_user_id: Uuid,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "INSERT INTO submissions
            (tenant_id, assignment_id, course_id, student_user_id)
         VALUES ($1,$2,$3,$4)
         ON CONFLICT (assignment_id, student_user_id)
            DO UPDATE SET updated_at = submissions.updated_at
         RETURNING *",
    )
    .bind(tenant_id)
    .bind(assignment_id)
    .bind(course_id)
    .bind(student_user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn fetch_by_id(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> sqlx::Result<Option<SubmissionRow>> {
    sqlx::query_as::<_, SubmissionRow>("SELECT * FROM submissions WHERE id=$1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
}

pub async fn list_for_assignment(
    tx: &mut Transaction<'_, Postgres>,
    assignment_id: Uuid,
) -> sqlx::Result<Vec<SubmissionRow>> {
    sqlx::query_as::<_, SubmissionRow>(
        "SELECT * FROM submissions WHERE assignment_id=$1
         ORDER BY submitted_at NULLS LAST, created_at",
    )
    .bind(assignment_id)
    .fetch_all(&mut **tx)
    .await
}

pub async fn patch_draft_fields(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    text_answer: Option<Option<&str>>,
    attachment_asset_ids: Option<&[Uuid]>,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "UPDATE submissions SET
            text_answer = CASE WHEN $2::bool THEN $3 ELSE text_answer END,
            attachment_asset_ids = COALESCE($4, attachment_asset_ids),
            updated_at = now()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(text_answer.is_some())
    .bind(text_answer.flatten())
    .bind(attachment_asset_ids)
    .fetch_one(&mut **tx)
    .await
}

pub async fn mark_submitted(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    is_late: bool,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "UPDATE submissions SET status='submitted', submitted_at=now(),
              is_late=$2, updated_at=now()
         WHERE id=$1 AND status IN ('draft','returned')
         RETURNING *",
    )
    .bind(id)
    .bind(is_late)
    .fetch_one(&mut **tx)
    .await
}

pub struct GradeFields<'a> {
    pub numeric_grade: Option<BigDecimal>,
    pub letter_grade: Option<&'a str>,
    pub passed: Option<bool>,
    pub student_visible_feedback: Option<&'a str>,
    pub teacher_only_notes: Option<&'a str>,
    pub grader_id: Uuid,
    pub release_now: bool,
}

pub async fn save_grade(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    g: GradeFields<'_>,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "UPDATE submissions SET
            status = 'graded',
            numeric_grade = $2,
            letter_grade = $3,
            passed = $4,
            student_visible_feedback = $5,
            teacher_only_notes = $6,
            graded_by_user_id = $7,
            graded_at = now(),
            released_at = CASE WHEN $8::bool THEN now() ELSE NULL END,
            updated_at = now()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(g.numeric_grade)
    .bind(g.letter_grade)
    .bind(g.passed)
    .bind(g.student_visible_feedback)
    .bind(g.teacher_only_notes)
    .bind(g.grader_id)
    .bind(g.release_now)
    .fetch_one(&mut **tx)
    .await
}

pub async fn mark_released(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "UPDATE submissions SET released_at=now(), updated_at=now()
         WHERE id=$1 AND status='graded' AND released_at IS NULL
         RETURNING *",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn return_for_resubmit(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> sqlx::Result<SubmissionRow> {
    sqlx::query_as::<_, SubmissionRow>(
        "UPDATE submissions SET
            status='returned',
            released_at=NULL,
            updated_at=now()
         WHERE id=$1 AND status IN ('submitted','graded')
         RETURNING *",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await
}
