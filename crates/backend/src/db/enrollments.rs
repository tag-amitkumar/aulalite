// crates/backend/src/db/enrollments.rs
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn generate_code() -> String {
    use rand::seq::SliceRandom;
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| *CODE_ALPHABET.choose(&mut rng).unwrap() as char)
        .collect()
}

pub async fn insert_code(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    code: &str,
    max_uses: Option<i32>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    created_by: Uuid,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO enrollment_codes
            (tenant_id, course_id, code, max_uses, expires_at, created_by)
         VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
    )
    .bind(tenant_id)
    .bind(course_id)
    .bind(code)
    .bind(max_uses)
    .bind(expires_at)
    .bind(created_by)
    .fetch_one(&mut **tx)
    .await
}

#[derive(Debug)]
pub struct LookedUpCode {
    pub code_id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub max_uses: Option<i32>,
    pub uses: i32,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn lookup_code_bypass_rls(pool: &PgPool, code: &str) -> sqlx::Result<Option<LookedUpCode>> {
    let row: Option<(Uuid, Uuid, Uuid, Option<i32>, i32, Option<chrono::DateTime<chrono::Utc>>)> =
        sqlx::query_as(
            "SELECT * FROM lookup_enrollment_code($1)",
        )
        .bind(code)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(code_id, tenant_id, course_id, max_uses, uses, expires_at)| LookedUpCode {
        code_id,
        tenant_id,
        course_id,
        max_uses,
        uses,
        expires_at,
    }))
}

pub async fn list_codes_for_course(
    pool: &PgPool,
    course_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, String, Option<i32>, i32, Option<chrono::DateTime<chrono::Utc>>)>> {
    sqlx::query_as(
        "SELECT id, code, max_uses, uses, expires_at
           FROM enrollment_codes
          WHERE course_id = $1
          ORDER BY created_at DESC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn revoke_code(
    tx: &mut Transaction<'_, Postgres>,
    code_id: Uuid,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE enrollment_codes SET expires_at = now() WHERE id = $1")
        .bind(code_id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
        > 0)
}

pub async fn lock_code_for_redeem(
    tx: &mut Transaction<'_, Postgres>,
    code_id: Uuid,
) -> sqlx::Result<Option<(Option<i32>, i32, Option<chrono::DateTime<chrono::Utc>>)>> {
    sqlx::query_as(
        "SELECT max_uses, uses, expires_at FROM enrollment_codes
          WHERE id = $1 FOR UPDATE",
    )
    .bind(code_id)
    .fetch_optional(&mut **tx)
    .await
}

pub async fn increment_uses(
    tx: &mut Transaction<'_, Postgres>,
    code_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE enrollment_codes SET uses = uses + 1 WHERE id = $1")
        .bind(code_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn ensure_tenant_membership_student(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO tenant_memberships (tenant_id, user_id, role, status)
         VALUES ($1, $2, 'student', 'active')
         ON CONFLICT (tenant_id, user_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn ensure_course_membership_student(
    tx: &mut Transaction<'_, Postgres>,
    course_id: Uuid,
    user_id: Uuid,
    tenant_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO course_memberships (course_id, user_id, tenant_id, role, status)
         VALUES ($1, $2, $3, 'student', 'active')
         ON CONFLICT (course_id, user_id) DO UPDATE SET status = 'active'",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
