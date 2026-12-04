// crates/backend/src/db/org_enrollment.rs
//! Student enrollment numbers (migration 20261104000095). Every function runs
//! in the caller's tenant-scoped transaction (RLS GUCs already set), normally
//! after `db::seats::lock_tenant_for_seat_mutation`.

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// Whether `number` already identifies someone in `tenant_id`: any
/// membership (active or not) other than `except_user`, or any pending
/// invitation. Case-insensitive, matching the unique indexes.
pub async fn number_in_use(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    number: &str,
    except_user: Option<Uuid>,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (
                    SELECT 1 FROM tenant_memberships
                     WHERE tenant_id = $1
                       AND lower(enrollment_number) = lower($2)
                       AND ($3::uuid IS NULL OR user_id <> $3)
                )
             OR EXISTS (
                    SELECT 1 FROM tenant_invitations
                     WHERE tenant_id = $1
                       AND status = 'pending'
                       AND lower(enrollment_number) = lower($2)
                )",
    )
    .bind(tenant_id)
    .bind(number)
    .bind(except_user)
    .fetch_one(&mut **tx)
    .await
}

/// A membership row as the members page shows it.
#[derive(Debug, sqlx::FromRow)]
pub struct MemberRow {
    pub user_id: Uuid,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub role: String,
    pub status: String,
    pub joined_at: chrono::DateTime<chrono::Utc>,
    pub enrollment_number: Option<String>,
}

/// Lock and read one membership (role, status) of `tenant_id`.
pub async fn lock_membership(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(
        "SELECT role, status FROM tenant_memberships
          WHERE tenant_id = $1 AND user_id = $2
          FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Set (or clear with `None`) a member's enrollment number.
pub async fn set_enrollment_number(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
    number: Option<&str>,
) -> sqlx::Result<MemberRow> {
    sqlx::query_as(
        "WITH updated AS (
            UPDATE tenant_memberships
               SET enrollment_number = $3, updated_at = now()
             WHERE tenant_id = $1 AND user_id = $2
            RETURNING user_id, role, status, joined_at, enrollment_number
         )
         SELECT u.user_id, usr.email::text AS email, usr.display_name,
                u.role, u.status, u.joined_at, u.enrollment_number
           FROM updated u
           JOIN users usr ON usr.id = u.user_id",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(number)
    .fetch_one(&mut **tx)
    .await
}

pub fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.is_unique_violation())
}

/// (status, title) of a course in `tenant_id`, share-locked for the
/// enrollment transaction.
pub async fn course_for_enrollment(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(
        "SELECT status, title FROM courses
          WHERE id = $1 AND tenant_id = $2
          FOR SHARE",
    )
    .bind(course_id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
}

/// The student membership a number identifies in `tenant_id`.
#[derive(Debug, sqlx::FromRow)]
pub struct NumberedStudent {
    pub user_id: Uuid,
    pub status: String,
    pub email: String,
    pub display_name: Option<String>,
    pub enrollment_number: String,
}

pub async fn student_by_number(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    number: &str,
) -> sqlx::Result<Option<NumberedStudent>> {
    sqlx::query_as(
        "SELECT tm.user_id, tm.status, u.email::text AS email, u.display_name,
                tm.enrollment_number
           FROM tenant_memberships tm
           JOIN users u ON u.id = tm.user_id
          WHERE tm.tenant_id = $1
            AND tm.role = 'student'
            AND lower(tm.enrollment_number) = lower($2)
            AND u.deleted_at IS NULL
          FOR SHARE OF tm",
    )
    .bind(tenant_id)
    .bind(number)
    .fetch_optional(&mut **tx)
    .await
}

/// A pending student invitation a number identifies: (id, email, number).
pub async fn pending_invitation_by_number(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    number: &str,
) -> sqlx::Result<Option<(Uuid, String, String)>> {
    sqlx::query_as(
        "SELECT id, email::text, enrollment_number
           FROM tenant_invitations
          WHERE tenant_id = $1
            AND status = 'pending'
            AND role = 'student'
            AND lower(enrollment_number) = lower($2)
          FOR SHARE",
    )
    .bind(tenant_id)
    .bind(number)
    .fetch_optional(&mut **tx)
    .await
}

/// (role, status) of the user's course membership, locked.
pub async fn course_membership_state(
    tx: &mut Transaction<'_, Postgres>,
    course_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(
        "SELECT role, status FROM course_memberships
          WHERE course_id = $1 AND user_id = $2
          FOR UPDATE",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Insert a new student course membership recorded as an enrollment by
/// number. The (course_id, user_id) primary key refuses a concurrent duplicate.
pub async fn insert_enrollment(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    user_id: Uuid,
    enrolled_by: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO course_memberships
            (course_id, user_id, tenant_id, role, status, enrolled_by, enrollment_method)
         VALUES ($1, $2, $3, 'student', 'active', $4, 'enrollment_number')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(tenant_id)
    .bind(enrolled_by)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

/// Re-activate a removed course membership as a fresh enrollment by number.
pub async fn reactivate_enrollment(
    tx: &mut Transaction<'_, Postgres>,
    course_id: Uuid,
    user_id: Uuid,
    enrolled_by: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE course_memberships
            SET role = 'student', status = 'active', joined_at = now(),
                enrolled_by = $3, enrollment_method = 'enrollment_number'
          WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(enrolled_by)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

/// Record an enrollment for an invited student who has not signed up yet.
/// Returns false when the same invitation is already pending for the course.
pub async fn insert_pending_enrollment(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    invitation_id: Uuid,
    course_id: Uuid,
    created_by: Uuid,
) -> sqlx::Result<bool> {
    let inserted = sqlx::query(
        "INSERT INTO pending_course_enrollments (tenant_id, invitation_id, course_id, created_by)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (invitation_id, course_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(invitation_id)
    .bind(course_id)
    .bind(created_by)
    .execute(&mut **tx)
    .await?;
    Ok(inserted.rows_affected() == 1)
}

/// One enrollment record: a student course membership (any method) or an
/// enrollment waiting for an invited student to sign up.
#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct EnrollmentRecordRow {
    pub course_id: Uuid,
    pub course_title: String,
    pub course_status: String,
    pub student_user_id: Option<Uuid>,
    pub student_name: Option<String>,
    pub student_email: String,
    pub enrollment_number: Option<String>,
    /// `active`, `removed` or `pending_sign_up`.
    pub status: String,
    pub enrolled_at: chrono::DateTime<chrono::Utc>,
    pub enrolled_by_name: Option<String>,
    /// `enrollment_number`, or null for other enrollment paths.
    pub method: Option<String>,
}

pub async fn list_records(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Option<Uuid>,
) -> sqlx::Result<Vec<EnrollmentRecordRow>> {
    sqlx::query_as(
        "SELECT * FROM (
             SELECT c.id AS course_id, c.title AS course_title, c.status AS course_status,
                    u.id AS student_user_id, u.display_name AS student_name,
                    u.email::text AS student_email, tm.enrollment_number,
                    cm.status, cm.joined_at AS enrolled_at,
                    COALESCE(NULLIF(btrim(eb.display_name), ''), eb.email::text) AS enrolled_by_name,
                    cm.enrollment_method AS method
               FROM course_memberships cm
               JOIN courses c ON c.id = cm.course_id
               JOIN users u ON u.id = cm.user_id
               LEFT JOIN tenant_memberships tm
                      ON tm.tenant_id = cm.tenant_id AND tm.user_id = cm.user_id
               LEFT JOIN users eb ON eb.id = cm.enrolled_by
              WHERE cm.tenant_id = $1
                AND cm.role = 'student'
                AND ($2::uuid IS NULL OR cm.course_id = $2)
             UNION ALL
             SELECT c.id, c.title, c.status, NULL::uuid, NULL::text,
                    ti.email::text, ti.enrollment_number,
                    'pending_sign_up', p.created_at,
                    COALESCE(NULLIF(btrim(eb.display_name), ''), eb.email::text),
                    'enrollment_number'
               FROM pending_course_enrollments p
               JOIN tenant_invitations ti ON ti.id = p.invitation_id AND ti.status = 'pending'
               JOIN courses c ON c.id = p.course_id
               LEFT JOIN users eb ON eb.id = p.created_by
              WHERE p.tenant_id = $1
                AND ($2::uuid IS NULL OR p.course_id = $2)
         ) records
         ORDER BY enrolled_at DESC
         LIMIT 500",
    )
    .bind(tenant_id)
    .bind(course_id)
    .fetch_all(&mut **tx)
    .await
}
