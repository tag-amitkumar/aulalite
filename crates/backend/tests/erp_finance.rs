// crates/backend/tests/erp_finance.rs
//
// DB tests for Phase 3 finance: generate -> pay -> ledger math. Mirrors the
// handler flow (structure + components snapshot, invoice totals, payment
// updates paid/status, balance generated column). Hermetic per test.

mod fixtures;

use fixtures::*;
use uuid::Uuid;

#[tokio::test]
async fn generate_pay_ledger_math() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    // Foundation + student.
    let campus: Uuid = sqlx::query_scalar(
        "INSERT INTO campuses (tenant_id, name, code, is_main)
         VALUES ($1, $2, $3, true) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("C-{}", Uuid::new_v4()))
    .bind(format!("c-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let year: Uuid = sqlx::query_scalar(
        "INSERT INTO academic_years (tenant_id, name, starts_on, ends_on, is_current, status)
         VALUES ($1, $2, '2026-04-01', '2027-03-31', false, 'ongoing') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("Y-{}", Uuid::new_v4()))
    .fetch_one(&pool)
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
    .fetch_one(&pool)
    .await
    .unwrap();
    let (student_user, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, student_user, "student").await;
    let student: Uuid = sqlx::query_scalar(
        "INSERT INTO student_profiles (tenant_id, user_id, admission_no, program_id,
                                       academic_year_id, guardian, address)
         VALUES ($1, $2, $3, $4, $5, '{}', '{}') RETURNING id",
    )
    .bind(tenant)
    .bind(student_user)
    .bind(format!("ADM-{}", Uuid::new_v4().simple()))
    .bind(program)
    .bind(year)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Fee structure + two components: 1000 + 500 = 1500 total.
    let structure: Uuid = sqlx::query_scalar(
        "INSERT INTO fee_structures (tenant_id, academic_year_id, program_id, name, currency, active)
         VALUES ($1, $2, $3, $4, 'INR', true) RETURNING id",
    )
    .bind(tenant)
    .bind(year)
    .bind(program)
    .bind(format!("FS-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    for (name, amount) in [("Tuition", "1000.00"), ("Transport", "500.00")] {
        sqlx::query(
            "INSERT INTO fee_components (tenant_id, fee_structure_id, name, amount)
             VALUES ($1, $2, $3, $4::numeric)",
        )
        .bind(tenant)
        .bind(structure)
        .bind(format!("{name}-{}", Uuid::new_v4().simple()))
        .bind(amount)
        .execute(&pool)
        .await
        .unwrap();
    }
    let comp_total: String = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount)::text, '0') FROM fee_components WHERE fee_structure_id = $1",
    )
    .bind(structure)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(comp_total, "1500.00");

    // Generate: snapshot total into the invoice (idempotent key is
    // (tenant, student, structure); here we insert once).
    let invoice: Uuid = sqlx::query_scalar(
        "INSERT INTO invoices (tenant_id, fee_structure_id, invoice_no, student_profile_id,
                               academic_year_id, total, discount_total, tax_total,
                               payable, paid, status, issued_at)
         VALUES ($1, $2, $3, $4, $5, 1500.00, 0, 0, 1500.00, 0, 'issued', now())
         RETURNING id",
    )
    .bind(tenant)
    .bind(structure)
    .bind(format!(
        "INV-{}",
        Uuid::new_v4().simple().to_string().to_uppercase()
    ))
    .bind(student)
    .bind(year)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO invoice_lines (tenant_id, invoice_id, component_name, amount)
         SELECT $1, $2, name, amount FROM fee_components WHERE fee_structure_id = $3",
    )
    .bind(tenant)
    .bind(invoice)
    .bind(structure)
    .execute(&pool)
    .await
    .unwrap();

    // Pay 600 (partial): payment + invoice update, like record_payment.
    sqlx::query(
        "INSERT INTO payments (tenant_id, invoice_id, receipt_no, amount, method, received_by, status)
         VALUES ($1, $2, $3, 600.00, 'upi', $4, 'success')",
    )
    .bind(tenant)
    .bind(invoice)
    .bind(format!("RCP-{}", Uuid::new_v4().simple().to_string().to_uppercase()))
    .bind(admin)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE invoices SET paid = 600.00, status = 'partial' WHERE id = $1")
        .bind(invoice)
        .execute(&pool)
        .await
        .unwrap();

    let (payable, paid, balance, status): (String, String, String, String) = sqlx::query_as(
        "SELECT payable::text, paid::text, balance::text, status FROM invoices WHERE id = $1",
    )
    .bind(invoice)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payable, "1500.00");
    assert_eq!(paid, "600.00");
    assert_eq!(balance, "900.00", "balance is payable - paid (generated)");
    assert_eq!(status, "partial");

    // Ledger math: billed = payable, paid = sum(success payments).
    let ledger_paid: String = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount)::text, '0') FROM payments
          WHERE invoice_id = $1 AND status = 'success'",
    )
    .bind(invoice)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ledger_paid, "600.00");

    // Pay the remainder: invoice flips to paid, balance 0.
    sqlx::query(
        "INSERT INTO payments (tenant_id, invoice_id, receipt_no, amount, method, received_by, status)
         VALUES ($1, $2, $3, 900.00, 'cash', $4, 'success')",
    )
    .bind(tenant)
    .bind(invoice)
    .bind(format!("RCP-{}", Uuid::new_v4().simple().to_string().to_uppercase()))
    .bind(admin)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE invoices SET paid = 1500.00, status = 'paid' WHERE id = $1")
        .bind(invoice)
        .execute(&pool)
        .await
        .unwrap();
    let (paid2, balance2, status2): (String, String, String) =
        sqlx::query_as("SELECT paid::text, balance::text, status FROM invoices WHERE id = $1")
            .bind(invoice)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(paid2, "1500.00");
    assert_eq!(balance2, "0.00");
    assert_eq!(status2, "paid");
}
