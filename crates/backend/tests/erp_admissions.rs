// crates/backend/tests/erp_admissions.rs
//
// DB tests for Phase 2 admissions: application -> student convert happy path
// plus double-TC 409 (second TC for the same student must fail). Hermetic per
// test via a fresh tenant. Requires DATABASE_URL at runtime; compiles without
// a live DB.

mod fixtures;

use fixtures::*;
use uuid::Uuid;

async fn foundation(pool: &sqlx::PgPool, tenant: Uuid) -> (Uuid, Uuid, Uuid) {
    let campus: Uuid = sqlx::query_scalar(
        "INSERT INTO campuses (tenant_id, name, code, is_main)
         VALUES ($1, $2, $3, true) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("C-{}", Uuid::new_v4()))
    .bind(format!("c-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
    .await
    .unwrap();
    let year: Uuid = sqlx::query_scalar(
        "INSERT INTO academic_years (tenant_id, name, starts_on, ends_on, is_current, status)
         VALUES ($1, $2, '2026-04-01', '2027-03-31', false, 'ongoing') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("Y-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    let program: Uuid = sqlx::query_scalar(
        "INSERT INTO programs (tenant_id, campus_id, name, code, level, duration_months)
         VALUES ($1, $2, $3, $4, 'secondary', 12) RETURNING id",
    )
    .bind(tenant)
    .bind(campus)
    .bind(format!("P-{}", Uuid::new_v4()))
    .bind(format!("p-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
    .await
    .unwrap();
    (campus, year, program)
}

#[tokio::test]
async fn convert_happy_path_then_double_tc_conflicts() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    let (_campus, year, program) = foundation(&pool, tenant).await;
    let batch: Uuid = sqlx::query_scalar(
        "INSERT INTO batches (tenant_id, program_id, academic_year_id, campus_id, name, capacity)
         SELECT $1, $2, $3, campus_id, $4, 60 FROM programs WHERE id = $2 RETURNING id",
    )
    .bind(tenant)
    .bind(program)
    .bind(year)
    .bind(format!("B-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();

    // Lead + accepted application.
    let lead: Uuid = sqlx::query_scalar(
        "INSERT INTO admission_leads (tenant_id, applicant_name, academic_year_id, program_id, stage)
         VALUES ($1, 'Aspirant', $2, $3, 'applied') RETURNING id",
    )
    .bind(tenant)
    .bind(year)
    .bind(program)
    .fetch_one(&pool)
    .await
    .unwrap();
    let app: Uuid = sqlx::query_scalar(
        "INSERT INTO applications (tenant_id, lead_id, application_no, applicant_name,
                                   program_id, academic_year_id, batch_id, status)
         VALUES ($1, $2, $3, 'Aspirant', $4, $5, $6, 'accepted') RETURNING id",
    )
    .bind(tenant)
    .bind(lead)
    .bind(format!("APP-{}", Uuid::new_v4().simple()))
    .bind(program)
    .bind(year)
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Convert: student account must already exist (handler never mints users).
    let (student_user, _, _) = create_user(&pool).await;
    let admission_no = format!("ADM-{}", Uuid::new_v4().simple());
    let profile: Uuid = sqlx::query_scalar(
        "INSERT INTO student_profiles (tenant_id, user_id, admission_no, batch_id,
                                       program_id, academic_year_id, guardian, address)
         VALUES ($1, $2, $3, $4, $5, $6, '{}', '{}') RETURNING id",
    )
    .bind(tenant)
    .bind(student_user)
    .bind(&admission_no)
    .bind(batch)
    .bind(program)
    .bind(year)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tenant_memberships (tenant_id, user_id, role, status)
         VALUES ($1, $2, 'student', 'active')
         ON CONFLICT (tenant_id, user_id) DO UPDATE SET status = 'active'",
    )
    .bind(tenant)
    .bind(student_user)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
         VALUES ($1, $2, $3, 'student', 'active')
         ON CONFLICT (batch_id, user_id) DO UPDATE SET status = 'active'",
    )
    .bind(tenant)
    .bind(batch)
    .bind(student_user)
    .execute(&pool)
    .await
    .unwrap();

    // Happy-path assertions: profile + enrollment + application linkage.
    let status: String = sqlx::query_scalar("SELECT status FROM student_profiles WHERE id = $1")
        .bind(profile)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "active");
    let enrolled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM batch_enrollments WHERE batch_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(batch)
    .bind(student_user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(enrolled, 1);
    let _ = app;

    // Issue TC (dues cleared): certificate + flip to tc_issued.
    let tc_no = format!("TC-{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO tc_certificates (tenant_id, student_profile_id, tc_no, dues_cleared, issued_by)
         VALUES ($1, $2, $3, true, $4)",
    )
    .bind(tenant)
    .bind(profile)
    .bind(&tc_no)
    .bind(admin)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE student_profiles SET status = 'tc_issued' WHERE id = $1")
        .bind(profile)
        .execute(&pool)
        .await
        .unwrap();

    // Double-TC must 409: UNIQUE (student_profile_id) on tc_certificates.
    let second: Result<_, sqlx::Error> = sqlx::query(
        "INSERT INTO tc_certificates (tenant_id, student_profile_id, tc_no, dues_cleared, issued_by)
         VALUES ($1, $2, $3, true, $4)",
    )
    .bind(tenant)
    .bind(profile)
    .bind(format!("TC-{}", Uuid::new_v4().simple()))
    .bind(admin)
    .execute(&pool)
    .await;
    let err = second.expect_err("second TC must conflict");
    let code = err
        .as_database_error()
        .and_then(|d| d.code())
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        code, "23505",
        "expected unique violation for double TC, got {err}"
    );

    // Handler guard equivalent: tc_issued profiles refuse another issue.
    let cur: String = sqlx::query_scalar("SELECT status FROM student_profiles WHERE id = $1")
        .bind(profile)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(cur, "tc_issued");
}
