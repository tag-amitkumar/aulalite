// crates/backend/src/handlers/platform.rs
//
// PLATFORM SUPER-ADMIN endpoints — cross-tenant management + production tenant
// provisioning for the Elementors staff role.
//
// AUTH MODEL: every endpoint here is gated SOLELY on `ctx.is_platform_admin`
// (the bool on RequestContext, NOT a TenantRole). These operate ACROSS ALL
// tenants, so — unlike the org-admin endpoints in handlers/admin.rs — they do
// NOT require a `ctx.tenant_id`: a platform admin may have no tenant membership.
// The reads/writes bypass per-tenant RLS via the SECURITY DEFINER functions in
// migration 20260530000001_platform_admin.sql (see db::platform).
//
// TENANT PROVISIONING: POST creates the tenant, then issues a PENDING
// `org_admin` tenant_invitation for `admin_email` via
// db::member_invitations::create_invitation. That invite is JIT-accepted by the
// existing accept_tenant_invitations_for_email path on the admin's first
// sign-in, (re)activating an `org_admin` tenant_memberships seat — so the new
// org admin joins automatically with no further platform action.
use axum::extract::{Extension, Path, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

// ===========================================================================
// DTOs — FIXED CONTRACT shared with the platform-admin frontend. Do NOT
// reorder/rename fields.
// ===========================================================================

#[derive(Serialize)]
pub struct TenantSummaryDto {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub member_count: i64,
    pub plan_id: Option<String>,
}

impl From<db::platform::TenantSummaryRow> for TenantSummaryDto {
    fn from(r: db::platform::TenantSummaryRow) -> Self {
        Self {
            id: r.id,
            slug: r.slug,
            name: r.name,
            status: r.status,
            created_at: r.created_at,
            member_count: r.member_count,
            plan_id: r.plan_id,
        }
    }
}

#[derive(Deserialize)]
pub struct CreateTenantBody {
    pub slug: String,
    pub name: String,
    pub admin_email: String,
}

#[derive(Deserialize)]
pub struct PatchTenantStatusBody {
    pub status: String,
}

// ===========================================================================
// Authorization + validation helpers
// ===========================================================================

/// Platform super-admin ONLY. Org-admins (or any TenantRole) are NOT enough.
fn require_platform_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.is_platform_admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Tenant lifecycle statuses settable via PATCH. Matches the tenants CHECK.
fn valid_status(status: &str) -> bool {
    matches!(status, "active" | "suspended" | "trialing")
}

/// The org_admin invite the new tenant is bootstrapped with.
const BOOTSTRAP_ADMIN_ROLE: &str = "org_admin";

// ===========================================================================
// Routers
// ===========================================================================

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/platform/tenants",
            routing::get(list_tenants).post(create_tenant),
        )
        .route(
            "/v1/platform/tenants/{id}",
            routing::patch(patch_tenant_status),
        )
}

/// Test-only router mirroring [`routes`] with a plain `PgPool` state so
/// integration tests can drive the endpoints under StubAuth.
#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route(
            "/v1/platform/tenants",
            routing::get(list_tenants_t).post(create_tenant_t),
        )
        .route(
            "/v1/platform/tenants/{id}",
            routing::patch(patch_tenant_status_t),
        )
        .with_state(TestState { pool })
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

// ===========================================================================
// Production handlers
// ===========================================================================

async fn list_tenants(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<TenantSummaryDto>>, ApiError> {
    list_inner(&s.pool, &ctx).await
}

async fn create_tenant(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateTenantBody>,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    create_inner(&s.pool, &ctx, b).await
}

async fn patch_tenant_status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchTenantStatusBody>,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    patch_status_inner(&s.pool, &ctx, id, b).await
}

// ===========================================================================
// Test wrappers
// ===========================================================================

async fn list_tenants_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<TenantSummaryDto>>, ApiError> {
    list_inner(&s.pool, &ctx).await
}

async fn create_tenant_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateTenantBody>,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    create_inner(&s.pool, &ctx, b).await
}

async fn patch_tenant_status_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(b): Json<PatchTenantStatusBody>,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    patch_status_inner(&s.pool, &ctx, id, b).await
}

// ===========================================================================
// Inner logic
// ===========================================================================

async fn list_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<Vec<TenantSummaryDto>>, ApiError> {
    require_platform_admin(ctx)?;
    let rows = db::platform::list_tenants(pool)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(TenantSummaryDto::from).collect()))
}

async fn create_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    b: CreateTenantBody,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    require_platform_admin(ctx)?;

    let slug = b.slug.trim();
    let name = b.name.trim();
    let admin_email = b.admin_email.trim();
    if admin_email.is_empty() {
        return Err(ApiError::Validation("admin_email is required".into()));
    }

    // Create the tenant (slug format validated in Rust first; duplicate slug
    // surfaces as a Conflict).
    let tenant_id = match db::platform::create_tenant(pool, slug, name)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        db::platform::CreateTenantOutcome::Created(id) => id,
        db::platform::CreateTenantOutcome::Invalid(reason) => {
            return Err(ApiError::Validation(reason.into()))
        }
        db::platform::CreateTenantOutcome::Conflict(reason) => {
            return Err(ApiError::Conflict(reason.into()))
        }
    };

    // Bootstrap the first org admin: a PENDING org_admin tenant_invitation that
    // the existing JIT path accepts on the admin's first sign-in. Reuses the
    // tenant member-invitation writer (runs under the NEW tenant's GUC + RLS).
    db::member_invitations::create_invitation(
        pool,
        tenant_id,
        admin_email,
        BOOTSTRAP_ADMIN_ROLE,
        ctx.user_id,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Audit-log against the new tenant, scoping the GUC to it so the
    // tenant_isolation RLS on audit_events is satisfied.
    {
        let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        db::audit::emit_audit_event(
            &mut tx,
            tenant_id,
            ctx.user_id,
            "platform.tenant.create",
            "tenant",
            tenant_id,
            Some(serde_json::json!({ "slug": slug, "admin_email": admin_email })),
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }

    // Re-read the summary for the response (member_count = 0, plan_id = None on
    // a brand-new tenant).
    let row = db::platform::get_tenant_summary(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(row.into()))
}

async fn patch_status_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
    b: PatchTenantStatusBody,
) -> Result<Json<TenantSummaryDto>, ApiError> {
    require_platform_admin(ctx)?;

    let status = b.status.trim();
    if !valid_status(status) {
        return Err(ApiError::Validation(format!("invalid status: {status}")));
    }

    let updated = db::platform::set_tenant_status(pool, id, status)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !updated {
        return Err(ApiError::NotFound);
    }

    // Audit-log against the affected tenant.
    {
        let mut tx = db::begin_with_context(pool, ctx.user_id, Some(id))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        db::audit::emit_audit_event(
            &mut tx,
            id,
            ctx.user_id,
            "platform.tenant.status",
            "tenant",
            id,
            Some(serde_json::json!({ "status": status })),
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }

    let row = db::platform::get_tenant_summary(pool, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(row.into()))
}

#[cfg(test)]
mod tests {
    use super::valid_status;

    #[test]
    fn valid_status_accepts_lifecycle_states() {
        for s in ["active", "suspended", "trialing"] {
            assert!(valid_status(s), "{s} should be valid");
        }
    }

    #[test]
    fn valid_status_rejects_unknown() {
        assert!(!valid_status("past_due"));
        assert!(!valid_status(""));
        assert!(!valid_status("Active"));
    }
}
