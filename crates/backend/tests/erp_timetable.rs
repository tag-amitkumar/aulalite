// crates/backend/tests/erp_timetable.rs
//
// DB tests for Phase 4 timetable conflict detection (batch / teacher / room
// 409s). Replicates the handler's half-open overlap probe:
//   starts_at < existing.ends AND existing.starts < ends, same day, date
//   windows overlap, status = 'active'. Hermetic per test.

mod fixtures;

use chrono::NaiveTime;
use fixtures::*;
use uuid::Uuid;

async fn conflict_probe(
    pool: &sqlx::PgPool,
    tenant: Uuid,
    exclude: Option<Uuid>,
    batch: Uuid,
    day: i16,
    starts: NaiveTime,
    ends: NaiveTime,
) -> Option<Uuid> {
    sqlx::query_scalar(
        "SELECT id FROM timetable_slots
          WHERE tenant_id = $1 AND status = 'active'
            AND day_of_week = $2
            AND starts_at < $3 AND ends_at > $4
            AND valid_from <= CURRENT_DATE
            AND (valid_to IS NULL OR valid_to >= CURRENT_DATE)
            AND batch_id = $5
            AND ($6::uuid IS NULL OR id <> $6)
          LIMIT 1",
    )
    .bind(tenant)
    .bind(day)
    .bind(ends)
    .bind(starts)
    .bind(batch)
    .bind(exclude)
    .fetch_optional(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn overlapping_slot_conflicts_409() {
    let pool = pool().await;
    let tenant = create_tenant(&pool).await;
    let (admin, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, admin, "org_admin").await;
    let (teacher, _, _) = create_user(&pool).await;
    attach_membership(&pool, tenant, teacher, "teacher").await;

    let room: Uuid = sqlx::query_scalar(
        "INSERT INTO rooms (tenant_id, name, code, capacity, kind, active)
         VALUES ($1, $2, $3, 40, 'classroom', true) RETURNING id",
    )
    .bind(tenant)
    .bind(format!("R-{}", Uuid::new_v4()))
    .bind(format!("rm-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let batch = Uuid::new_v4();

    // Existing active slot: Mon 09:00-10:00.
    let slot: Uuid = sqlx::query_scalar(
        "INSERT INTO timetable_slots (tenant_id, batch_id, day_of_week, starts_at, ends_at,
                                      teacher_id, room_id, valid_from, status)
         VALUES ($1, $2, 1, '09:00'::time, '10:00'::time, $3, $4, CURRENT_DATE, 'active')
         RETURNING id",
    )
    .bind(tenant)
    .bind(batch)
    .bind(teacher)
    .bind(room)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Overlap 09:30-10:30 on the same batch/day must hit (409).
    let hit = conflict_probe(
        &pool,
        tenant,
        None,
        batch,
        1,
        NaiveTime::from_hms_opt(9, 30, 0).unwrap(),
        NaiveTime::from_hms_opt(10, 30, 0).unwrap(),
    )
    .await;
    assert_eq!(hit, Some(slot), "overlapping batch slot must conflict");

    // Adjacent 10:00-11:00 is half-open (ends == starts) and must NOT hit.
    let miss = conflict_probe(
        &pool,
        tenant,
        None,
        batch,
        1,
        NaiveTime::from_hms_opt(10, 0, 0).unwrap(),
        NaiveTime::from_hms_opt(11, 0, 0).unwrap(),
    )
    .await;
    assert_eq!(miss, None, "adjacent slot must not conflict");

    // Different day must NOT hit.
    let other_day = conflict_probe(
        &pool,
        tenant,
        None,
        batch,
        2,
        NaiveTime::from_hms_opt(9, 30, 0).unwrap(),
        NaiveTime::from_hms_opt(10, 30, 0).unwrap(),
    )
    .await;
    assert_eq!(other_day, None);

    // Self-exclusion (patch path) must NOT hit its own row.
    let self_hit = conflict_probe(
        &pool,
        tenant,
        Some(slot),
        batch,
        1,
        NaiveTime::from_hms_opt(9, 30, 0).unwrap(),
        NaiveTime::from_hms_opt(10, 30, 0).unwrap(),
    )
    .await;
    assert_eq!(self_hit, None, "excluding self must clear the conflict");

    // Teacher-dimension probe (same teacher, different batch) must also hit.
    let teacher_hit: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM timetable_slots
          WHERE tenant_id = $1 AND status = 'active'
            AND day_of_week = 1
            AND starts_at < '10:30'::time AND ends_at > '09:30'::time
            AND teacher_id = $2 LIMIT 1",
    )
    .bind(tenant)
    .bind(teacher)
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert_eq!(teacher_hit, Some(slot));

    // Room-dimension probe must also hit.
    let room_hit: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM timetable_slots
          WHERE tenant_id = $1 AND status = 'active'
            AND day_of_week = 1
            AND starts_at < '10:30'::time AND ends_at > '09:30'::time
            AND room_id = $2 LIMIT 1",
    )
    .bind(tenant)
    .bind(room)
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert_eq!(room_hit, Some(slot));
}
