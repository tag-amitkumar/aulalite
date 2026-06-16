// crates/backend/src/db/sso.rs
//! Enterprise SSO data layer: per-tenant OIDC IdP configuration plus the
//! short-lived authorization-request state needed to complete the OIDC
//! authorization-code flow.
//!
//! Two tables:
//!   * `tenant_sso_configs` — one OIDC IdP per tenant (issuer, client id/secret,
//!     discovery/endpoint URLs, enabled flag). Tenant-scoped under RLS exactly
//!     like `announcements` for the org-admin management path; PLUS a
//!     `system_context` SELECT so the UNAUTHENTICATED `/v1/sso/:slug/start`
//!     handler can resolve a tenant's config cross-tenant (it has no
//!     `app.tenant_id` until the tenant is resolved from the slug).
//!   * `sso_login_states` — server-side `state`/`nonce` for one in-flight login,
//!     created at `/start` and consumed (deleted) at `/callback`. Written and
//!     read by the UNAUTHENTICATED handlers, so it is reached exclusively via
//!     the `system_context` policies (`app.system='on'`).
//!
//! Client secrets live in the DB; they are NEVER returned to the browser (the
//! `SsoConfigRow` surfaced to the admin omits the secret — see the handler DTO).
//!
//! Uses ONLY runtime sqlx (no compile-time macros — there is no DATABASE_URL at
//! build time).
use sqlx::PgPool;
use uuid::Uuid;

use super::begin_system_context;

/// Full per-tenant OIDC config as stored. The client_secret is included here so
/// the callback can use it for the token exchange; the HANDLER strips it before
/// serializing anything to a client.
#[derive(Debug, Clone)]
pub struct SsoConfig {
    pub tenant_id: Uuid,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub authorize_url: String,
    pub token_url: String,
    pub jwks_url: String,
    pub enabled: bool,
}

/// Set the tenant GUC the RLS policy depends on, inside `tx`.
async fn set_tenant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

type ConfigTuple = (Uuid, String, String, String, String, String, String, bool);

fn config_from_tuple(t: ConfigTuple) -> SsoConfig {
    SsoConfig {
        tenant_id: t.0,
        issuer: t.1,
        client_id: t.2,
        client_secret: t.3,
        authorize_url: t.4,
        token_url: t.5,
        jwks_url: t.6,
        enabled: t.7,
    }
}

const SELECT_COLS: &str =
    "tenant_id, issuer, client_id, client_secret, authorize_url, token_url, jwks_url, enabled";

/// Org-admin upsert of the tenant's OIDC config. Tenant-scoped.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_config(
    pool: &PgPool,
    tenant_id: Uuid,
    issuer: &str,
    client_id: &str,
    client_secret: &str,
    authorize_url: &str,
    token_url: &str,
    jwks_url: &str,
    enabled: bool,
) -> sqlx::Result<SsoConfig> {
    let mut tx = pool.begin().await?;
    set_tenant(&mut tx, tenant_id).await?;
    let row: ConfigTuple = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO tenant_sso_configs
             (tenant_id, issuer, client_id, client_secret, authorize_url, token_url, jwks_url, enabled)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id) DO UPDATE
             SET issuer = EXCLUDED.issuer,
                 client_id = EXCLUDED.client_id,
                 client_secret = EXCLUDED.client_secret,
                 authorize_url = EXCLUDED.authorize_url,
                 token_url = EXCLUDED.token_url,
                 jwks_url = EXCLUDED.jwks_url,
                 enabled = EXCLUDED.enabled,
                 updated_at = now()
         RETURNING {SELECT_COLS}"
    )))
    .bind(tenant_id)
    .bind(issuer)
    .bind(client_id)
    .bind(client_secret)
    .bind(authorize_url)
    .bind(token_url)
    .bind(jwks_url)
    .bind(enabled)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(config_from_tuple(row))
}

/// Fetch the tenant's config (owner/admin path). Tenant-scoped.
pub async fn get_config(pool: &PgPool, tenant_id: Uuid) -> sqlx::Result<Option<SsoConfig>> {
    let mut tx = pool.begin().await?;
    set_tenant(&mut tx, tenant_id).await?;
    let row: Option<ConfigTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SELECT_COLS} FROM tenant_sso_configs WHERE tenant_id = $1"
    )))
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.map(config_from_tuple))
}

/// Resolve an ENABLED OIDC config by the tenant's slug, cross-tenant. Used by
/// the unauthenticated `/v1/sso/:slug/start` and `/callback` handlers, which run
/// before tenant resolution and therefore elevate to `app.system='on'` (guarded
/// by the `system_context_select` policies on both `tenants` and
/// `tenant_sso_configs`). Returns `None` when the slug is unknown, has no config,
/// or the config is disabled.
pub async fn get_enabled_config_by_slug(
    pool: &PgPool,
    slug: &str,
) -> sqlx::Result<Option<SsoConfig>> {
    let mut tx = begin_system_context(pool).await?;
    let row: Option<ConfigTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SELECT_COLS}
           FROM tenant_sso_configs c
           JOIN tenants t ON t.id = c.tenant_id
          WHERE t.slug = $1 AND c.enabled = true"
    )))
    .bind(slug)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.map(config_from_tuple))
}

/// Resolve an ENABLED OIDC config by tenant_id, cross-context. Used at callback
/// time, where the tenant_id is carried in the persisted login state.
pub async fn get_enabled_config_by_tenant(
    pool: &PgPool,
    tenant_id: Uuid,
) -> sqlx::Result<Option<SsoConfig>> {
    let mut tx = begin_system_context(pool).await?;
    let row: Option<ConfigTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SELECT_COLS} FROM tenant_sso_configs WHERE tenant_id = $1 AND enabled = true"
    )))
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.map(config_from_tuple))
}

// ---------------------------------------------------------------------------
// In-flight login state (state + nonce), system-context only.
// ---------------------------------------------------------------------------

/// A consumed login-state row: the values needed to validate the callback.
#[derive(Debug, Clone)]
pub struct LoginState {
    pub tenant_id: Uuid,
    pub nonce: String,
    pub redirect_uri: String,
    /// PKCE (RFC 7636) `code_verifier` we minted at `/start`; replayed on the
    /// token exchange so the IdP can bind the code to this client.
    pub code_verifier: String,
}

/// Persist one in-flight authorization request keyed by the random `state`.
/// Cross-context (system) write — the `/start` handler is unauthenticated.
pub async fn insert_login_state(
    pool: &PgPool,
    state: &str,
    tenant_id: Uuid,
    nonce: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> sqlx::Result<()> {
    let mut tx = begin_system_context(pool).await?;
    sqlx::query(
        "INSERT INTO sso_login_states (state, tenant_id, nonce, redirect_uri, code_verifier)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(state)
    .bind(tenant_id)
    .bind(nonce)
    .bind(redirect_uri)
    .bind(code_verifier)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Atomically consume (delete + return) a login state by its `state` value, but
/// only if it has not expired (15-minute TTL). Returns `None` when the state is
/// unknown or expired — both treated as an invalid callback. Cross-context.
pub async fn take_login_state(pool: &PgPool, state: &str) -> sqlx::Result<Option<LoginState>> {
    let mut tx = begin_system_context(pool).await?;
    // `code_verifier` may be NULL on rows written before the PKCE migration; we
    // coalesce to '' so the (transitional) row still resolves and the token
    // exchange simply omits a verifier the IdP never received a challenge for.
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "DELETE FROM sso_login_states
          WHERE state = $1 AND created_at > now() - interval '15 minutes'
         RETURNING tenant_id, nonce, redirect_uri, COALESCE(code_verifier, '')",
    )
    .bind(state)
    .fetch_optional(&mut *tx)
    .await?;
    // Opportunistic GC of any other expired rows in the same tx.
    sqlx::query("DELETE FROM sso_login_states WHERE created_at <= now() - interval '15 minutes'")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row.map(
        |(tenant_id, nonce, redirect_uri, code_verifier)| LoginState {
            tenant_id,
            nonce,
            redirect_uri,
            code_verifier,
        },
    ))
}

/// JIT-provision an SSO-authenticated user into `tenant_id` as a member: ensure
/// a `tenant_memberships` row exists (default role `student`) and is `active`.
/// Cross-context (system) — the callback runs before normal tenant resolution.
/// Idempotent: re-login never downgrades an existing role, only re-activates.
pub async fn ensure_tenant_membership(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    default_role: &str,
) -> sqlx::Result<()> {
    let mut tx = begin_system_context(pool).await?;
    sqlx::query(
        "INSERT INTO tenant_memberships (tenant_id, user_id, role, status)
         VALUES ($1, $2, $3, 'active')
         ON CONFLICT (tenant_id, user_id) DO UPDATE
             SET status = 'active', updated_at = now()",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(default_role)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
