use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CONNECTION, UPGRADE};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::Response;
use percent_encoding::percent_decode_str;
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
    let token =
        resolve_token(&req).ok_or_else(|| ApiError::Unauthorized("missing bearer token".into()))?;

    let claims = match state.verifier.verify(&token).await {
        Ok(claims) => claims,
        Err(verify_err) => {
            // 1) local-login bypass token (dev only)
            if let Some(c) = state.local_login.claims_for_token(&token) {
                c
            } else if let Some(secret) = crate::services::oidc::session_secret_from_env() {
                // 2) self-signed enterprise-SSO session token (HS256)
                crate::services::oidc::verify_session_token(&secret, &token).ok_or_else(|| {
                    ApiError::Unauthorized(format!("token verification failed: {verify_err}"))
                })?
            } else {
                return Err(ApiError::Unauthorized(format!(
                    "token verification failed: {verify_err}"
                )));
            }
        }
    };

    let user = ensure_user(&state.pool, &claims)
        .await
        .map_err(|err| ApiError::Internal(format!("user provisioning failed: {err}")))?;

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| ApiError::Internal(format!("transaction begin failed: {err}")))?;

    // NOTE: `set_config(name, value, true)` is transaction-LOCAL. The GUC is
    // discarded when this tx commits below. It is set here only so the
    // `tenant_memberships` lookup that follows can satisfy its RLS policy
    // (`user_id = current_setting('app.user_id', true)::uuid`). Handlers
    // that need RLS context (`app.tenant_id`, `app.user_id`) on subsequent
    // queries MUST re-issue `set_config` at the start of their own
    // transactions — use `crate::db::set_request_guc(tx, user_id, tenant_id)`
    // for the standard call. This is unconditional once `aulalite_app`
    // (migration `20260517000020_app_role.sql`) is the connecting role;
    // until then the existing superuser connection bypasses RLS anyway and
    // the call is defence-in-depth.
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

    // Single-row lookup: platform-admin flag + the token-revocation cutoff.
    let (is_platform_admin, tokens_valid_after): (bool, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT is_platform_admin, tokens_valid_after FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| ApiError::Internal(err.to_string()))?;

    // Token revocation ("sign out everywhere" / account deletion): reject any
    // token issued before the user's cutoff. Fail-CLOSED only when the column
    // is non-null; a null cutoff (the common case) never rejects. `iat` is in
    // whole seconds, so compare against the cutoff second to avoid racing a
    // token minted in the same second as the revocation.
    if let Some(cutoff) = tokens_valid_after {
        if claims.iat < cutoff.timestamp() {
            return Err(ApiError::Unauthorized("token revoked".into()));
        }
    }

    // MFA step-up gate (opt-in via AULALITE_MFA_ENFORCE=on; default OFF => fail
    // open). When a user has TOTP enabled, only tokens that carry a verified
    // second factor may proceed. The SSO session token (iss == SSO_SESSION_ISS)
    // and MFA challenge route are exempt for now. `is_enabled` itself fails open
    // (returns false on any DB/table error).
    let mfa_enforced = mfa_enforcement_enabled();
    let challenge_request = is_mfa_challenge_request(&req);
    if mfa_enforced {
        let user_mfa_enabled = crate::db::mfa::is_enabled(&state.pool, user.user_id).await;
        let sso_session_token = claims.iss == crate::services::oidc::SSO_SESSION_ISS;
        if should_require_mfa_step_up(
            mfa_enforced,
            user_mfa_enabled,
            sso_session_token,
            challenge_request,
        ) {
            return Err(ApiError::Unauthorized("mfa_required".into()));
        }
    }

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

fn resolve_token(req: &Request) -> Option<String> {
    if let Some(token) = bearer_header(req.headers()) {
        return Some(token.to_string());
    }
    if is_websocket_upgrade(req.headers()) {
        if let Some(query) = req.uri().query() {
            return query_access_token(query);
        }
    }
    None
}

fn mfa_enforcement_enabled() -> bool {
    std::env::var("AULALITE_MFA_ENFORCE")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn is_mfa_challenge_request(req: &Request) -> bool {
    req.method() == Method::POST && req.uri().path() == "/v1/auth/mfa/challenge"
}

fn should_require_mfa_step_up(
    enforcement_enabled: bool,
    user_mfa_enabled: bool,
    sso_session_token: bool,
    challenge_request: bool,
) -> bool {
    enforcement_enabled && user_mfa_enabled && !sso_session_token && !challenge_request
}

fn bearer_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    let upgrade_is_websocket = headers
        .get(UPGRADE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    let connection_has_upgrade = headers
        .get(CONNECTION)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
        })
        .unwrap_or(false);
    upgrade_is_websocket && connection_has_upgrade
}

fn query_access_token(query: &str) -> Option<String> {
    query.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        if key != "access_token" || value.is_empty() {
            return None;
        }
        let decoded = percent_decode_str(value).decode_utf8().ok()?;
        let decoded = decoded.into_owned();
        if decoded.is_empty() {
            None
        } else {
            Some(decoded)
        }
    })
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
    use std::ffi::OsString;
    use std::sync::Mutex;

    use axum::body::Body;
    use axum::http::{Method, Request};

    use super::{
        is_mfa_challenge_request, mfa_enforcement_enabled, parse_role, should_require_mfa_step_up,
    };

    static MFA_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvVarGuard {
        key: &'static str,
        original: Option<OsString>,
    }

    impl EnvVarGuard {
        fn capture(key: &'static str) -> Self {
            Self {
                key,
                original: std::env::var_os(key),
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match self.original.as_ref() {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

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

    #[test]
    fn mfa_challenge_route_identifies_post_challenge() {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/v1/auth/mfa/challenge")
            .body(Body::empty())
            .unwrap();

        assert!(is_mfa_challenge_request(&req));
    }

    #[test]
    fn mfa_challenge_route_rejects_other_methods_and_paths() {
        let get_challenge = Request::builder()
            .method(Method::GET)
            .uri("/v1/auth/mfa/challenge")
            .body(Body::empty())
            .unwrap();
        let disable_mfa = Request::builder()
            .method(Method::POST)
            .uri("/v1/me/mfa/disable")
            .body(Body::empty())
            .unwrap();

        assert!(!is_mfa_challenge_request(&get_challenge));
        assert!(!is_mfa_challenge_request(&disable_mfa));
    }

    #[test]
    fn mfa_step_up_required_only_for_enforced_mfa_user_non_sso_non_challenge() {
        assert!(should_require_mfa_step_up(true, true, false, false));

        for (enforcement_enabled, user_mfa_enabled, sso_session_token, challenge_request) in [
            (false, true, false, false),
            (true, false, false, false),
            (true, true, true, false),
            (true, true, false, true),
        ] {
            assert!(!should_require_mfa_step_up(
                enforcement_enabled,
                user_mfa_enabled,
                sso_session_token,
                challenge_request,
            ));
        }
    }

    #[test]
    fn mfa_enforcement_enabled_reads_truthy_values() {
        let _guard = MFA_ENV_LOCK.lock().unwrap();
        let _env = EnvVarGuard::capture("AULALITE_MFA_ENFORCE");

        for value in ["1", "true", "yes", "on", " TRUE "] {
            std::env::set_var("AULALITE_MFA_ENFORCE", value);
            assert!(
                mfa_enforcement_enabled(),
                "{value:?} should enable MFA enforcement"
            );
        }

        for value in ["0", "false", "no", "off", ""] {
            std::env::set_var("AULALITE_MFA_ENFORCE", value);
            assert!(
                !mfa_enforcement_enabled(),
                "{value:?} should not enable MFA enforcement"
            );
        }

        std::env::remove_var("AULALITE_MFA_ENFORCE");
        assert!(!mfa_enforcement_enabled());
    }
}
