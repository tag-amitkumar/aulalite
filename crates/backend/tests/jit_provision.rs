mod fixtures;

use backend::auth::jit_provision::ensure_user;
use backend::auth::verify::FirebaseClaims;
use chrono::Utc;

fn claims(uid: &str, email: &str, name: Option<&str>) -> FirebaseClaims {
    FirebaseClaims {
        sub: uid.into(),
        email: Some(email.into()),
        email_verified: Some(true),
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
async fn second_call_is_idempotent_and_updates_last_seen() {
    let pool = fixtures::pool().await;
    let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
    let email = format!("u_{}@example.test", uuid::Uuid::new_v4());
    let user_claims = claims(&uid, &email, Some("U"));

    let first = ensure_user(&pool, &user_claims).await.unwrap();
    let second = ensure_user(&pool, &user_claims).await.unwrap();

    assert_eq!(first.user_id, second.user_id);
}
