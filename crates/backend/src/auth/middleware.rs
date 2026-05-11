use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;
use sqlx::PgPool;

use crate::auth::{jit_provision::ensure_user, local_login::LocalLoginConfig, verify::Verifier};
use crate::context::RequestContext;
use crate::error::ApiError;

#[derive(Clone)]
pub struct AuthState {
    pub pool: PgPool,
    pub verifier: Arc<Verifier>,
    pub local_login: LocalLoginConfig,
}

pub async fn require_auth(
    State(state): State<AuthState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::Unauthorized("missing bearer token".into()))?
        .to_string();

    let claims = if let Some(claims) = state.local_login.claims_for_token(&token) {
        claims
    } else {
        state
            .verifier
            .verify(&token)
            .await
            .map_err(|err| ApiError::Unauthorized(format!("token verification failed: {err}")))?
    };

    let user = ensure_user(&state.pool, &claims)
        .await
        .map_err(|err| ApiError::Internal(format!("user provisioning failed: {err}")))?;

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| ApiError::Internal(format!("transaction begin failed: {err}")))?;

    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user.user_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::Internal(err.to_string()))?;

    let membership: Option<(uuid::Uuid, String)> = sqlx::query_as(
        r#"
        SELECT tm.tenant_id, tm.role
        FROM tenant_memberships tm
        WHERE tm.user_id = $1 AND tm.status = 'active'
        ORDER BY tm.joined_at ASC
        LIMIT 1
        "#,
    )
    .bind(user.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::Internal(format!("membership lookup failed: {err}")))?;

    tx.commit()
        .await
        .map_err(|err| ApiError::Internal(format!("transaction commit failed: {err}")))?;

    let is_platform_admin: bool =
        sqlx::query_scalar("SELECT is_platform_admin FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| ApiError::Internal(err.to_string()))?;

    let (tenant_id, tenant_role) = match membership {
        Some((tenant_id, role)) => (Some(tenant_id), Some(parse_role(&role)?)),
        None => (None, None),
    };

    let context = RequestContext {
        user_id: user.user_id,
        firebase_uid: user.firebase_uid,
        email: user.email,
        display_name: user.display_name,
        tenant_id,
        tenant_role,
        is_platform_admin,
    };

    req.extensions_mut().insert(context);
    Ok(next.run(req).await)
}

fn parse_role(role: &str) -> Result<core_types::TenantRole, ApiError> {
    Ok(match role {
        "org_admin" => core_types::TenantRole::OrgAdmin,
        "teacher" => core_types::TenantRole::Teacher,
        "ta" => core_types::TenantRole::Ta,
        "student" => core_types::TenantRole::Student,
        "parent" => core_types::TenantRole::Parent,
        other => return Err(ApiError::Internal(format!("unknown role: {other}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::parse_role;

    #[test]
    fn parse_role_maps_database_values() {
        assert_eq!(
            parse_role("org_admin").unwrap(),
            core_types::TenantRole::OrgAdmin
        );
        assert_eq!(
            parse_role("teacher").unwrap(),
            core_types::TenantRole::Teacher
        );
        assert_eq!(parse_role("ta").unwrap(), core_types::TenantRole::Ta);
        assert_eq!(
            parse_role("student").unwrap(),
            core_types::TenantRole::Student
        );
        assert_eq!(
            parse_role("parent").unwrap(),
            core_types::TenantRole::Parent
        );
    }
}
