// crates/backend/tests/erp_exams.rs
//
// DB tests for Phase 5 exams: paper guards (pass <= max) and bulk marks
// validation (exceeds-max / absent-with-marks / negative / required). The
// numeric guards live app-side in the handler; the CHECKs below are the DB
// backstops. Hermetic per test.

mod fixtures;

use fixtures::*;
use uuid::Uuid;

async fn exam_with_paper(
    pool: &sqlx::PgPool,
    tenant: Uuid,
    max_marks: &str,
    pass_marks: &str,
) -> (Uuid, Uuid) {
    let exam: Uuid = sqlx::query_scalar(
        "INSERT INTO exams (tenant_id, name, starts_on, ends_on, status)
         VALUES ($1, $2, CURRENT_DATE, CURRENT_DATE + 7, 'draft') RETURNING id",
    )
    .bind(tenant)
    .bind(format!("Exam-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    let paper: Uuid = sqlx::query_scalar(
        "INSERT INTO exam_papers (tenant_id, exam_id, subject, max_marks, pass_marks, exam_on)
         VALUES ($1, $2, $3, $4::numeric, $5::numeric, now() + interval '1 day')
         RETURNING id",
    )
    .bind(tenant)
    .bind(exam)
    .bind(format!("Maths-{}", Uuid::new_v4().simple()))
    .bind(max_marks)
    .bind(pass_marks)
    .fetch_one(pool)
    .await
    .unwrap();
    (exam, paper)
}

fn validate_mark(marks: Option<f64>, is_absent: bool, max: f64) -> Result<(), &'static str> {
    match (is_absent, marks) {
        (true, Some(_)) => Err("absent_with_marks"),
        (false, Some(m)) => {
            if !m.is_finite() || m < 0.0 {
                return Err("marks_negative");
            }
            if m > max {
                return Err("marks_exceeds_max");
            }
            Ok(())
        }
        (false, None) => Err("marks_required_when_present"),
        (true, None) => Ok(()),
    }
}

#[tokio::test]
async fn marks_validation_and_paper_guards() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;

    // Paper guard: pass_marks > max_marks violates CHECK (pass <= max).
    let (_e, paper) = exam_with_paper(&pool, tenant, "100.00", "40.00").await;
    let bad_paper: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO exam_papers (tenant_id, exam_id, subject, max_marks, pass_marks, exam_on)
         SELECT $1, id, 'Bad', 50::numeric, 60::numeric, now() FROM exams WHERE tenant_id = $1 LIMIT 1
         RETURNING id",
    )
    .bind(tenant)
    .fetch_one(&pool)
    .await;
    assert!(bad_paper.is_err(), "pass > max must violate the CHECK");
    let code = bad_paper
        .unwrap_err()
        .as_database_error()
        .and_then(|d| d.code())
        .unwrap_or_default()
        .to_string();
    assert_eq!(code, "23514");

    // Handler-side validation matrix (mirrors bulk_upsert_marks).
    assert_eq!(validate_mark(Some(80.0), false, 100.0), Ok(()));
    assert_eq!(
        validate_mark(Some(150.0), false, 100.0),
        Err("marks_exceeds_max")
    );
    assert_eq!(
        validate_mark(Some(10.0), true, 100.0),
        Err("absent_with_marks")
    );
    assert_eq!(
        validate_mark(None, false, 100.0),
        Err("marks_required_when_present")
    );
    assert_eq!(
        validate_mark(Some(-1.0), false, 100.0),
        Err("marks_negative")
    );
    assert_eq!(validate_mark(None, true, 100.0), Ok(()));

    // Valid present mark persists; absent row carries NULL marks.
    let s1 = Uuid::new_v4();
    let s2 = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO exam_marks (tenant_id, exam_paper_id, student_profile_id, marks_obtained, is_absent)
         VALUES ($1, $2, $3, 80::numeric, false)",
    )
    .bind(tenant)
    .bind(paper)
    .bind(s1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO exam_marks (tenant_id, exam_paper_id, student_profile_id, marks_obtained, is_absent)
         VALUES ($1, $2, $3, NULL, true)",
    )
    .bind(tenant)
    .bind(paper)
    .bind(s2)
    .execute(&pool)
    .await
    .unwrap();

    // DB backstop: absent + marks violates CHECK (is_absent => marks NULL).
    let absent_with_marks: Result<_, sqlx::Error> = sqlx::query(
        "INSERT INTO exam_marks (tenant_id, exam_paper_id, student_profile_id, marks_obtained, is_absent)
         VALUES ($1, $2, $3, 10::numeric, true)",
    )
    .bind(tenant)
    .bind(paper)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await;
    assert!(absent_with_marks.is_err());
    assert_eq!(
        absent_with_marks
            .unwrap_err()
            .as_database_error()
            .and_then(|d| d.code())
            .unwrap_or_default()
            .to_string(),
        "23514"
    );

    // Upsert: re-putting s1 updates the row (ON CONFLICT DO UPDATE).
    sqlx::query(
        "INSERT INTO exam_marks (tenant_id, exam_paper_id, student_profile_id, marks_obtained, is_absent)
         VALUES ($1, $2, $3, 90::numeric, false)
         ON CONFLICT (tenant_id, exam_paper_id, student_profile_id) DO UPDATE
         SET marks_obtained = EXCLUDED.marks_obtained, updated_at = now()",
    )
    .bind(tenant)
    .bind(paper)
    .bind(s1)
    .execute(&pool)
    .await
    .unwrap();
    let got: String = sqlx::query_scalar(
        "SELECT marks_obtained::text FROM exam_marks
          WHERE exam_paper_id = $1 AND student_profile_id = $2",
    )
    .bind(paper)
    .bind(s1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(got, "90.00");
}
