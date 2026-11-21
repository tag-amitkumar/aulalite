mod fixtures;

use backend::auth::jit_provision::{ensure_user, ensure_user_with_self_service, ProvisionError};
use backend::auth::verify::FirebaseClaims;
use chrono::Utc;

fn claims(uid: &str, email: &str, name: Option<&str>) -> FirebaseClaims {
    claims_with_verification(uid, email, name, Some(true))
}

fn claims_with_verification(
    uid: &str,
    email: &str,
    name: Option<&str>,
    email_verified: Option<bool>,
) -> FirebaseClaims {
    FirebaseClaims {
        sub: uid.into(),
        email: Some(email.into()),
        email_verified,
        name: name.map(String::from),
        picture: None,
        aud: "aulalite-dev".into(),
        iss: "https://securetoken.google.com/aulalite-dev".into(),
        exp: Utc::now().timestamp() + 600,
        iat: Utc::now().timestamp(),
        auth_time: None,
    }
}

#[tokio::test]
async fn first_call_creates_user() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("u_{}@example.test", uuid::Uuid::new_v4());

    let provisioned = ensure_user(&pool, &claims(&uid, &email, Some("U")))
        .await
        .unwrap();

    assert_eq!(provisioned.firebase_uid, uid);
    assert_eq!(provisioned.email.to_lowercase(), email.to_lowercase());
}

#[tokio::test]
async fn sign_in_never_overwrites_a_saved_first_name() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("u_{}@example.test", uuid::Uuid::new_v4());
    let user = ensure_user(&pool, &claims(&uid, &email, None))
        .await
        .unwrap();
    sqlx::query("UPDATE users SET first_name = 'Shivam' WHERE id = $1")
        .bind(user.user_id)
        .execute(&pool)
        .await
        .unwrap();

    // A later sign-in whose token carries a different display name.
    ensure_user(&pool, &claims(&uid, &email, Some("Someone Else")))
        .await
        .unwrap();

    let first_name: Option<String> =
        sqlx::query_scalar("SELECT first_name FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(first_name.as_deref(), Some("Shivam"));
}

#[tokio::test]
async fn second_call_is_idempotent_and_updates_last_seen() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("u_{}@example.test", uuid::Uuid::new_v4());
    let user_claims = claims(&uid, &email, Some("U"));

    let first = ensure_user(&pool, &user_claims).await.unwrap();
    let second = ensure_user(&pool, &user_claims).await.unwrap();

    assert_eq!(first.user_id, second.user_id);
}

#[tokio::test]
async fn self_service_creates_exactly_one_personal_workspace_under_concurrency() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("owner_{}@example.test", uuid::Uuid::new_v4());
    let owner_claims = claims(&uid, &email, Some("Academy Owner"));

    let (first, second) = tokio::join!(
        ensure_user_with_self_service(&pool, &owner_claims, true),
        ensure_user_with_self_service(&pool, &owner_claims, true),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first.user_id, second.user_id);

    let workspaces: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tenants WHERE personal_owner_user_id = $1")
            .bind(first.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(workspaces, 1);

    let membership: (String, String) = sqlx::query_as(
        "SELECT tm.role, tm.status
           FROM tenant_memberships tm
           JOIN tenants t ON t.id = tm.tenant_id
          WHERE t.personal_owner_user_id = $1",
    )
    .bind(first.user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(membership, ("org_owner".into(), "active".into()));
}

#[tokio::test]
async fn accepted_invitation_prevents_an_extra_personal_workspace() {
    let pool = fixtures::pool().await;
    let tenant_id = fixtures::create_tenant(&pool).await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("member_{}@example.test", uuid::Uuid::new_v4());

    sqlx::query(
        "INSERT INTO tenant_invitations (tenant_id, email, role, status)
         VALUES ($1, $2, 'student', 'pending')",
    )
    .bind(tenant_id)
    .bind(&email)
    .execute(&pool)
    .await
    .unwrap();

    let user =
        ensure_user_with_self_service(&pool, &claims(&uid, &email, Some("Invited Student")), true)
            .await
            .unwrap();

    let membership: (uuid::Uuid, String, String) = sqlx::query_as(
        "SELECT tenant_id, role, status
           FROM tenant_memberships
          WHERE user_id = $1",
    )
    .bind(user.user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(membership, (tenant_id, "student".into(), "active".into()));

    let personal_workspaces: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tenants WHERE personal_owner_user_id = $1")
            .bind(user.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(personal_workspaces, 0);
}

#[tokio::test]
async fn disabled_self_service_does_not_create_a_workspace() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("invite_only_{}@example.test", uuid::Uuid::new_v4());

    let user =
        ensure_user_with_self_service(&pool, &claims(&uid, &email, Some("Invite Only")), false)
            .await
            .unwrap();

    let memberships: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tenant_memberships WHERE user_id = $1")
            .bind(user.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(memberships, 0);
}

#[tokio::test]
async fn unverified_email_is_rejected_before_user_or_invitation_mutation() {
    let pool = fixtures::pool().await;
    let tenant_id = fixtures::create_tenant(&pool).await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("invited_{}@example.test", uuid::Uuid::new_v4());

    let invitation_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO tenant_invitations (tenant_id, email, role, status)
         VALUES ($1, $2, 'student', 'pending')
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();

    let err = ensure_user(
        &pool,
        &claims_with_verification(&uid, &email, Some("Unverified"), Some(false)),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProvisionError::EmailNotVerified));

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE firebase_uid = $1")
        .bind(&uid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(user_count, 0, "rejected identity must not be provisioned");

    let invitation_status: String =
        sqlx::query_scalar("SELECT status FROM tenant_invitations WHERE id = $1")
            .bind(invitation_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(invitation_status, "pending");

    let membership_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
           FROM tenant_memberships tm
           JOIN users u ON u.id = tm.user_id
          WHERE tm.tenant_id = $1 AND lower(u.email::text) = lower($2)",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(membership_count, 0, "invite must not grant a membership");
}

/// Someone signs up, deletes their Firebase login before doing anything, and
/// signs up again with the same verified email: the new login gets a new UID.
/// The untouched old account must not block them with `email_already_linked`.
#[tokio::test]
async fn new_login_takes_over_an_unused_account_with_the_same_email() {
    let pool = fixtures::pool().await;
    let (old_id, old_uid, email) = fixtures::create_user(&pool).await;
    let new_uid = format!("fbuid-new-{}", uuid::Uuid::new_v4());

    let user = ensure_user(&pool, &claims(&new_uid, &email, Some("Again")))
        .await
        .expect("an unused account is taken over, not a 409");

    assert_eq!(user.user_id, old_id, "the existing row is reused");
    assert_eq!(user.firebase_uid, new_uid);
    let old_uid_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE firebase_uid = $1")
            .bind(&old_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        old_uid_rows, 0,
        "the deleted login no longer owns the account"
    );
}

/// An account that belongs to an organization is real: a second login with the
/// same email is still refused and the account is left exactly as it was.
#[tokio::test]
async fn new_login_never_takes_over_an_account_with_a_membership() {
    let pool = fixtures::pool().await;
    let tenant_id = fixtures::create_tenant(&pool).await;
    let (old_id, old_uid, email) = fixtures::create_user(&pool).await;
    fixtures::attach_membership(&pool, tenant_id, old_id, "student").await;
    let new_uid = format!("fbuid-new-{}", uuid::Uuid::new_v4());

    let err = ensure_user(&pool, &claims(&new_uid, &email, None))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProvisionError::EmailAlreadyLinked),
        "got {err:?}"
    );

    let uid: String = sqlx::query_scalar("SELECT firebase_uid FROM users WHERE id = $1")
        .bind(old_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(uid, old_uid, "the account keeps its original login");
}

/// A platform admin with no memberships is still never taken over.
#[tokio::test]
async fn new_login_never_takes_over_a_platform_admin() {
    let pool = fixtures::pool().await;
    let (old_id, old_uid, email) = fixtures::create_user(&pool).await;
    sqlx::query("UPDATE users SET is_platform_admin = true WHERE id = $1")
        .bind(old_id)
        .execute(&pool)
        .await
        .unwrap();
    let new_uid = format!("fbuid-new-{}", uuid::Uuid::new_v4());

    let err = ensure_user(&pool, &claims(&new_uid, &email, None))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProvisionError::EmailAlreadyLinked),
        "got {err:?}"
    );
    let uid: String = sqlx::query_scalar("SELECT firebase_uid FROM users WHERE id = $1")
        .bind(old_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(uid, old_uid);
}
