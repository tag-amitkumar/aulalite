// crates/backend/tests/erp_compliance.rs
//
// DB tests for Phase 6 compliance builders (UDISE / AISHE / GST / board /
// audit). Calls the public pure builders in handlers::erp_comms with an
// RLS-scoped tx, so no full AppState is needed. Hermetic per test.

mod fixtures;

use fixtures::*;
use uuid::Uuid;

async fn seed_minimal(pool: &sqlx::PgPool, tenant: Uuid, admin: Uuid) -> (Uuid, Uuid) {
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
         VALUES ($1, $2, $3, $4, 'secondary', 24) RETURNING id",
    )
    .bind(tenant)
    .bind(campus)
    .bind(format!("P-{}", Uuid::new_v4()))
    .bind(format!("p-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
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
    .bind(format!("B-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
    .await
    .unwrap();

    // One student with gender/category in guardian + category column.
    let (su, _, _) = create_user(pool).await;
    attach_membership(pool, tenant, su, "student").await;
    sqlx::query(
        "INSERT INTO student_profiles (tenant_id, user_id, admission_no, batch_id,
                                       program_id, academic_year_id, category, guardian, address)
         VALUES ($1, $2, $3, $4, $5, $6, 'general', '{\"gender\": \"female\"}', '{}')",
    )
    .bind(tenant)
    .bind(su)
    .bind(format!("ADM-{}", Uuid::new_v4().simple()))
    .bind(batch)
    .bind(program)
    .bind(year)
    .execute(pool)
    .await
    .unwrap();

    // One staff + one room.
    let (staff_user, _, _) = create_user(pool).await;
    sqlx::query(
        "INSERT INTO staff_profiles (tenant_id, user_id, employee_code, designation,
                                     department, employment_type, qualifications, status)
         VALUES ($1, $2, $3, 'TGT', 'Science', 'full_time', '[{\"degree\": \"B.Ed\"}]', 'active')",
    )
    .bind(tenant)
    .bind(staff_user)
    .bind(format!("E-{}", Uuid::new_v4().simple()))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO rooms (tenant_id, campus_id, name, code, capacity, kind, active)
         VALUES ($1, $2, $3, $4, 40, 'classroom', true)",
    )
    .bind(tenant)
    .bind(campus)
    .bind(format!("R-{}", Uuid::new_v4()))
    .bind(format!("rm-{}", Uuid::new_v4().simple()))
    .execute(pool)
    .await
    .unwrap();

    // One invoice with tax, one exam + report card, one audit event.
    let student: Uuid =
        sqlx::query_scalar("SELECT id FROM student_profiles WHERE tenant_id = $1 LIMIT 1")
            .bind(tenant)
            .fetch_one(pool)
            .await
            .unwrap();
    let structure: Uuid = sqlx::query_scalar(
        "INSERT INTO fee_structures (tenant_id, academic_year_id, program_id, name, currency, active)
         VALUES ($1, $2, $3, $4, 'INR', true) RETURNING id",
    )
    .bind(tenant)
    .bind(year)
    .bind(program)
    .bind(format!("FS-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO fee_components (tenant_id, fee_structure_id, name, amount)
         VALUES ($1, $2, 'Tuition', 1000.00)",
    )
    .bind(tenant)
    .bind(structure)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO invoices (tenant_id, fee_structure_id, invoice_no, student_profile_id,
                               academic_year_id, total, discount_total, tax_total,
                               payable, paid, status, issued_at)
         VALUES ($1, $2, $3, $4, $5, 1000.00, 0, 90.00, 1090.00, 0, 'issued', now())",
    )
    .bind(tenant)
    .bind(structure)
    .bind(format!(
        "INV-{}",
        Uuid::new_v4().simple().to_string().to_uppercase()
    ))
    .bind(student)
    .bind(year)
    .execute(pool)
    .await
    .unwrap();

    let exam: Uuid = sqlx::query_scalar(
        "INSERT INTO exams (tenant_id, academic_year_id, name, starts_on, ends_on, status)
         VALUES ($1, $2, $3, CURRENT_DATE, CURRENT_DATE + 1, 'published') RETURNING id",
    )
    .bind(tenant)
    .bind(year)
    .bind(format!("Finals-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO report_cards (tenant_id, exam_id, student_profile_id,
                                   total_obtained, total_max, percentage, rank, result, published)
         VALUES ($1, $2, $3, 80, 100, 80.00, 1, 'pass', true)",
    )
    .bind(tenant)
    .bind(exam)
    .bind(student)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_events (tenant_id, actor_user_id, action, resource_type, resource_id)
         VALUES ($1, $2, 'student.create', 'student_profile', $3)",
    )
    .bind(tenant)
    .bind(admin)
    .bind(student)
    .execute(pool)
    .await
    .unwrap();

    (year, student)
}

async fn scoped_tx(
    pool: &sqlx::PgPool,
    tenant: Uuid,
    user: Uuid,
) -> sqlx::Transaction<'_, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

#[tokio::test]
async fn udise_builder_counts_seed() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;
    let (year, _) = seed_minimal(&pool, tenant, admin).await;

    let mut tx = scoped_tx(&pool, tenant, admin).await;
    let v = backend::handlers::erp_comms::build_udise_payload(&mut tx, tenant, Some(year))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(v["report"], "udise");
    assert_eq!(v["total_students"], 1);
    assert_eq!(v["by_program"].as_array().unwrap().len(), 1);
    assert_eq!(v["by_batch"].as_array().unwrap().len(), 1);
    assert_eq!(v["by_gender_category"][0]["gender"], "female");
    assert_eq!(v["staff_by_designation"][0]["designation"], "TGT");
    assert_eq!(v["rooms"]["total"], 1);
}

#[tokio::test]
async fn aishe_gst_board_audit_builders_return_shapes() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;
    let (year, _) = seed_minimal(&pool, tenant, admin).await;

    let mut tx = scoped_tx(&pool, tenant, admin).await;
    let aishe = backend::handlers::erp_comms::build_aishe_payload(&mut tx, tenant, Some(year))
        .await
        .unwrap();
    assert_eq!(aishe["programs"].as_array().unwrap().len(), 1);
    assert_eq!(aishe["programs"][0]["duration_months"], 24);
    assert_eq!(aishe["programs"][0]["enrollments"], 1);
    assert_eq!(aishe["staff_qualifications"][0]["qualified"], 1);

    let gst = backend::handlers::erp_comms::build_gst_payload(&mut tx, tenant, Some(year))
        .await
        .unwrap();
    assert_eq!(gst["totals"]["invoices"], 1);
    assert_eq!(gst["totals"]["tax_total"], "90.00");
    assert_eq!(gst["by_month"].as_array().unwrap().len(), 1);

    let board = backend::handlers::erp_comms::build_board_payload(&mut tx, tenant, Some(year))
        .await
        .unwrap();
    assert_eq!(board["by_batch"][0]["passed"], 1);
    assert_eq!(board["by_batch"][0]["pass_pct"], 100.0);

    let audit = backend::handlers::erp_comms::build_audit_payload(&mut tx, tenant, Some(year))
        .await
        .unwrap();
    assert!(audit["by_action"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["action"] == "student.create"));
    tx.commit().await.unwrap();
}
