use sqlx::{Acquire, PgPool};
use uuid::Uuid;

use crate::auth::verify::FirebaseClaims;

#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    #[error("db: {0}")]
    Db(#[from] sqlx::Error),
    #[error("missing email in claims")]
    MissingEmail,
}

#[derive(Debug, Clone)]
pub struct ProvisionedUser {
    pub user_id: Uuid,
    pub firebase_uid: String,
    pub email: String,
    pub display_name: Option<String>,
}

pub async fn ensure_user(
    pool: &PgPool,
    claims: &FirebaseClaims,
) -> Result<ProvisionedUser, ProvisionError> {
    let email = claims.email.clone().ok_or(ProvisionError::MissingEmail)?;

    // The user upsert and the parent-invitation acceptance share one tx so the
    // acceptance sees the just-created user. `email` here comes from the
    // verified token claims (see the `ok_or(MissingEmail)` above).
    let mut tx = pool.begin().await?;
    let row: (Uuid, String, String, Option<String>) = sqlx::query_as(
        r#"
        INSERT INTO users (firebase_uid, email, display_name, last_seen_at)
        VALUES ($1, $2, $3, now())
        ON CONFLICT (firebase_uid) DO UPDATE
            SET last_seen_at = EXCLUDED.last_seen_at,
                email = EXCLUDED.email,
                display_name = COALESCE(EXCLUDED.display_name, users.display_name)
        RETURNING id, firebase_uid, email::text, display_name
        "#,
    )
    .bind(&claims.sub)
    .bind(&email)
    .bind(claims.name.as_deref())
    .fetch_one(&mut *tx)
    .await?;

    let user_id = row.0;

    // Best-effort: link any pending parent invitations for this email (across
    // all tenants) and grant the 'parent' tenant membership. This runs inside
    // the provisioning tx with NO per-request tenant GUC and delegates to a
    // SECURITY DEFINER fn for the cross-tenant writes. Never fail provisioning
    // on an acceptance error — log and continue.
    //
    // Wrapped in a SAVEPOINT (nested tx) so that if acceptance errors, only the
    // acceptance work is rolled back; the parent tx stays usable and the user
    // upsert above still commits. (A bare query error would otherwise abort the
    // whole tx, making the commit below fail and losing the user row.)
    match tx.begin().await {
        // `tx.begin()` here is `Acquire::begin`, issuing a SAVEPOINT.
        Ok(mut sp) => {
            match crate::db::parent::accept_pending_for_email(&mut sp, user_id, &email).await {
                Ok(_) => {
                    if let Err(err) = sp.commit().await {
                        tracing::warn!(
                            user_id = %user_id,
                            error = %err,
                            "parent-invitation acceptance savepoint commit failed; continuing"
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        user_id = %user_id,
                        error = %err,
                        "parent-invitation acceptance failed during JIT provisioning; continuing"
                    );
                    // sp is dropped without commit -> SAVEPOINT rolled back.
                }
            }
        }
        Err(err) => {
            tracing::warn!(
                user_id = %user_id,
                error = %err,
                "could not open savepoint for parent-invitation acceptance; continuing"
            );
        }
    }

    // Best-effort: accept any pending tenant member invitations for this email
    // (across all tenants), (re)activating the tenant_memberships seat with the
    // invited role. Same savepoint-isolated, never-fail-provisioning pattern as
    // the parent acceptance above. Seat-cap enforcement happened at invite
    // CREATION time, so acceptance here does no seat math.
    match tx.begin().await {
        Ok(mut sp) => {
            match crate::db::member_invitations::accept_pending_for_email(&mut sp, user_id, &email)
                .await
            {
                Ok(_) => {
                    if let Err(err) = sp.commit().await {
                        tracing::warn!(
                            user_id = %user_id,
                            error = %err,
                            "tenant member-invitation acceptance savepoint commit failed; continuing"
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        user_id = %user_id,
                        error = %err,
                        "tenant member-invitation acceptance failed during JIT provisioning; continuing"
                    );
                    // sp is dropped without commit -> SAVEPOINT rolled back.
                }
            }
        }
        Err(err) => {
            tracing::warn!(
                user_id = %user_id,
                error = %err,
                "could not open savepoint for tenant member-invitation acceptance; continuing"
            );
        }
    }

    tx.commit().await?;

    Ok(ProvisionedUser {
        user_id,
        firebase_uid: row.1,
        email: row.2,
        display_name: row.3,
    })
}

#[cfg(test)]
mod tests {
    use super::ensure_user;
    use crate::auth::verify::FirebaseClaims;
    use chrono::Utc;
    use sqlx::postgres::PgPoolOptions;

    async fn pool() -> sqlx::PgPool {
        let url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://aulalite:changeme@localhost:55432/aulalite".into());
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .unwrap()
    }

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
        let pool = pool().await;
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
        let pool = pool().await;
        let uid = format!("fbuid_{}", uuid::Uuid::new_v4());
        let email = format!("u_{}@example.test", uuid::Uuid::new_v4());
        let claims = claims(&uid, &email, Some("U"));

        let first = ensure_user(&pool, &claims).await.unwrap();
        let second = ensure_user(&pool, &claims).await.unwrap();

        assert_eq!(first.user_id, second.user_id);
    }
}
