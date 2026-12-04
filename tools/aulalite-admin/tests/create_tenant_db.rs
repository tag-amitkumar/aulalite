//! Runs the real `aulalite-admin` binary against a migrated database.
//! Needs `DATABASE_URL` (a schema-owner connection to a THROWAWAY database);
//! built only with `--features db-tests`.

use std::process::Command;

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a test database");
    sqlx::PgPool::connect(&url).await.unwrap()
}

async fn create_owner(pool: &sqlx::PgPool) -> String {
    let email = format!("owner-{}@example.test", uuid::Uuid::new_v4());
    sqlx::query("INSERT INTO users (firebase_uid, email) VALUES ($1, $2)")
        .bind(format!("fbuid-{}", uuid::Uuid::new_v4()))
        .bind(&email)
        .execute(pool)
        .await
        .unwrap();
    email
}

fn create_tenant(slug: &str, email: &str, status: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_aulalite-admin"))
        .args([
            "create-tenant",
            "--slug",
            slug,
            "--name",
            "Resonance Test",
            "--owner-email",
            email,
            "--status",
            status,
            "--organization-type",
            "educational_institution",
        ])
        .env(
            "MIGRATION_DATABASE_URL",
            std::env::var("DATABASE_URL").unwrap(),
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "create-tenant failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// (subscription status, subscription trial end is NULL, tenant trial end is
/// NULL, access allowed now, access allowed if the clock were 30 days later)
async fn subscription_state(pool: &sqlx::PgPool, slug: &str) -> (String, bool, bool, bool, bool) {
    sqlx::query_as(
        "SELECT s.status,
                s.trial_ends_at IS NULL,
                t.trial_ends_at IS NULL,
                tenant_access_allowed(t.id),
                t.status IN ('active', 'trialing')
                  AND (s.status = 'active'
                       OR (s.status = 'trialing'
                           AND COALESCE(s.trial_ends_at, t.trial_ends_at) > now() + interval '30 days'))
           FROM tenants t
           JOIN subscriptions s ON s.tenant_id = t.id
          WHERE t.slug = $1",
    )
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn active_status_creates_an_active_subscription_without_trial_expiry() {
    let pool = pool().await;
    let email = create_owner(&pool).await;
    let slug = format!("org-{}", uuid::Uuid::new_v4().simple());
    create_tenant(&slug, &email, "active");

    let (status, sub_trial_null, tenant_trial_null, allowed_now, allowed_later) =
        subscription_state(&pool, &slug).await;
    assert_eq!(status, "active");
    assert!(sub_trial_null, "an active organization has no trial end");
    assert!(tenant_trial_null, "an active organization has no trial end");
    assert!(allowed_now);
    assert!(
        allowed_later,
        "an active organization must not lock after the trial window"
    );
}

#[tokio::test]
async fn trialing_status_keeps_the_fourteen_day_trial() {
    let pool = pool().await;
    let email = create_owner(&pool).await;
    let slug = format!("org-{}", uuid::Uuid::new_v4().simple());
    create_tenant(&slug, &email, "trialing");

    let (status, sub_trial_null, _, allowed_now, allowed_later) =
        subscription_state(&pool, &slug).await;
    assert_eq!(status, "trialing");
    assert!(!sub_trial_null);
    assert!(allowed_now);
    assert!(!allowed_later, "a trial still ends after 14 days");
}
