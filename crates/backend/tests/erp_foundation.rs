// crates/backend/tests/erp_foundation.rs
//
// DB tests for Phase 1 ERP foundation (campuses / academic years / terms /
// programs / batches / enrollments). Hermetic: unique tenant per test via the
// shared fixtures helper. Requires DATABASE_URL at runtime; compiles without
// a live DB.

mod fixtures;

use fixtures::*;
use uuid::Uuid;

async fn setup_year(pool: &sqlx::PgPool, tenant: Uuid, name: &str, is_current: bool) -> Uuid {
    let suffix = Uuid::new_v4().simple().to_string()[..8].to_string();
    sqlx::query_scalar(
        "INSERT INTO academic_years (tenant_id, name, starts_on, ends_on, is_current, status)
         VALUES ($1, $2, '2026-04-01', '2027-03-31', $3, 'ongoing')
         RETURNING id",
    )
    .bind(tenant)
    .bind(format!("{name}-{suffix}"))
    .bind(is_current)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn foundation_crud_roundtrip() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    // Campus CRUD.
    let campus: Uuid = sqlx::query_scalar(
        "INSERT INTO campuses (tenant_id, name, code, is_main)
         VALUES ($1, $2, $3, true) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("Main-{}", Uuid::new_v4()))
    .bind(format!("main-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();

    let year = setup_year(&pool, tenant, "Y", false).await;

    // Program + batch.
    let program: Uuid = sqlx::query_scalar(
        "INSERT INTO programs (tenant_id, campus_id, name, code, level, duration_months)
         VALUES ($1, $2, $3, $4, 'secondary', 12) RETURNING id",
    )
    .bind(tenant)
    .bind(campus)
    .bind(format!("Science-{}", Uuid::new_v4()))
    .bind(format!("sci-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();

    let batch: Uuid = sqlx::query_scalar(
        "INSERT INTO batches (tenant_id, program_id, academic_year_id, campus_id, name, capacity)
         VALUES ($1, $2, $3, $4, $5, 60) RETURNING id",
    )
    .bind(tenant)
    .bind(program)
    .bind(year)
    .bind(campus)
    .bind(format!("XB-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();

    // Enroll a student member.
    let (student, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, student, "student").await;
    let enroll: Uuid = sqlx::query_scalar(
        "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
         VALUES ($1, $2, $3, 'student', 'active') RETURNING id",
    )
    .bind(tenant)
    .bind(batch)
    .bind(student)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Read-back: enrollment count via the same subselect the handler uses.
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM batch_enrollments WHERE batch_id = $1 AND status = 'active'",
    )
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);

    // Patch campus name, then delete enrollment + batch (cascade covers
    // enrollments, but we delete explicitly to assert the path).
    sqlx::query("UPDATE campuses SET name = $1 WHERE id = $2")
        .bind("Renamed Campus")
        .bind(campus)
        .execute(&pool)
        .await
        .unwrap();
    let renamed: String = sqlx::query_scalar("SELECT name FROM campuses WHERE id = $1")
        .bind(campus)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(renamed, "Renamed Campus");

    sqlx::query("DELETE FROM batch_enrollments WHERE id = $1")
        .bind(enroll)
        .execute(&pool)
        .await
        .unwrap();
    let res = sqlx::query("DELETE FROM batches WHERE id = $1")
        .bind(batch)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(res.rows_affected(), 1);
}

#[tokio::test]
async fn one_current_year_enforced() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    let y1 = setup_year(&pool, tenant, "Current", true).await;
    let y2 = setup_year(&pool, tenant, "Next", false).await;

    // Direct second current must fail on the partial unique index.
    let dup: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO academic_years (tenant_id, name, starts_on, ends_on, is_current, status)
         VALUES ($1, $2, '2027-04-01', '2028-03-31', true, 'upcoming') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("Dup-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await;
    let err = dup.expect_err("second current year must violate the partial index");
    let code = err
        .as_database_error()
        .and_then(|d| d.code())
        .unwrap_or_default()
        .to_string();
    assert_eq!(code, "23505", "expected unique violation, got {err}");

    // Transactional flip (the handler's clear + set) leaves exactly one current.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE academic_years SET is_current = false WHERE tenant_id = $1")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE academic_years SET is_current = true WHERE id = $1")
        .bind(y2)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let currents: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM academic_years WHERE tenant_id = $1 AND is_current = true",
    )
    .bind(tenant)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(currents, 1);
    let is_y2: bool = sqlx::query_scalar("SELECT is_current FROM academic_years WHERE id = $1")
        .bind(y2)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(is_y2);
    let is_y1: bool = sqlx::query_scalar("SELECT is_current FROM academic_years WHERE id = $1")
        .bind(y1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!is_y1);
}
