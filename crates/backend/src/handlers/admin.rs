// crates/backend/src/handlers/admin.rs
//
// Admin-only endpoints. Currently exposes the audit-event read API for
// org admins and platform admins.
use axum::extract::{Extension, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

#[derive(Deserialize, Default)]
pub struct AuditQuery {
    /// Maximum rows to return. Clamped to [1, 200].
    #[serde(default)]
    pub limit: Option<i64>,
    /// Cursor: return events strictly older than this timestamp (RFC 3339).
    #[serde(default)]
    pub before: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Serialize)]
pub struct AuditEventDto {
    pub id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_email: Option<String>,
    pub actor_display_name: Option<String>,
    pub action: String,
    pub resource_type: String,
    pub resource_id: Uuid,
    pub metadata: Option<serde_json::Value>,
    pub occurred_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
pub struct AuditListResponse {
    pub events: Vec<AuditEventDto>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/admin/audit", routing::get(list_audit))
        .route(
            "/v1/admin/tenant",
            routing::get(get_tenant).patch(patch_tenant),
        )
        .route(
            "/v1/admin/tenant/memberships",
            routing::get(list_memberships),
        )
        .route(
            "/v1/admin/tenant/memberships/:user_id",
            routing::patch(patch_membership),
        )
        .route("/v1/admin/file-assets", routing::get(list_file_assets))
}

#[derive(Deserialize, Default)]
pub struct PatchTenantBody {
    pub name: Option<String>,
    pub recording_default: Option<bool>,
    pub recording_retention_days: Option<i32>,
}

async fn patch_tenant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<PatchTenantBody>,
) -> Result<Json<TenantDto>, ApiError> {
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;
    if let Some(days) = b.recording_retention_days {
        if !(1..=3650).contains(&days) {
            return Err(ApiError::BadRequest(
                "recording_retention_days must be between 1 and 3650".into(),
            ));
        }
    }

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<(
        Uuid,
        String,
        String,
        String,
        bool,
        i32,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "UPDATE tenants
            SET name = COALESCE($2, name),
                recording_default = COALESCE($3, recording_default),
                recording_retention_days = COALESCE($4, recording_retention_days),
                updated_at = now()
          WHERE id = $1
        RETURNING id, slug, name, status, recording_default,
                  recording_retention_days, created_at",
    )
    .bind(tenant_id)
    .bind(b.name.as_deref())
    .bind(b.recording_default)
    .bind(b.recording_retention_days)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (id, slug, name, status, recording_default, recording_retention_days, created_at) =
        row.ok_or(ApiError::NotFound)?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "tenant.patch",
        "tenant",
        tenant_id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(TenantDto {
        id,
        slug,
        name,
        status,
        recording_default,
        recording_retention_days,
        created_at,
    }))
}

#[derive(Deserialize, Default)]
pub struct PatchMembershipBody {
    pub role: Option<String>,
    pub status: Option<String>,
}

async fn patch_membership(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    axum::extract::Path(user_id): axum::extract::Path<Uuid>,
    Json(b): Json<PatchMembershipBody>,
) -> Result<Json<MembershipDto>, ApiError> {
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    // Validate enums against the CHECK constraints on tenant_memberships
    if let Some(role) = b.role.as_deref() {
        if !matches!(role, "org_admin" | "teacher" | "ta" | "student" | "parent") {
            return Err(ApiError::BadRequest(format!(
                "invalid role: {role}"
            )));
        }
    }
    if let Some(status) = b.status.as_deref() {
        if !matches!(status, "active" | "invited" | "suspended") {
            return Err(ApiError::BadRequest(format!(
                "invalid status: {status}"
            )));
        }
    }

    // SEAT CHECK: re-activating a membership (target status 'active' from a
    // currently non-active state) CONSUMES a seat, so apply the same tenant-wide
    // seat cap used by member-invitation creation. Role-only changes, or patches
    // that leave the member already active, skip the check.
    if b.status.as_deref() == Some("active") {
        let current_status: Option<String> = {
            let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            let s: Option<String> = sqlx::query_scalar(
                "SELECT status FROM tenant_memberships
                  WHERE tenant_id = $1 AND user_id = $2",
            )
            .bind(tenant_id)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
            tx.commit()
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            s
        };
        // Only consume a seat when transitioning FROM a non-active state.
        if current_status.as_deref().is_some_and(|s| s != "active") {
            let usage = db::seats::seat_usage(&state.pool, tenant_id)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            if usage.would_block() {
                return Err(ApiError::Conflict(
                    crate::handlers::member_invitations::SEAT_LIMIT_REACHED.into(),
                ));
            }
        }
    }

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<(
        Uuid,
        Option<String>,
        Option<String>,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "WITH updated AS (
            UPDATE tenant_memberships
                SET role = COALESCE($3, role),
                    status = COALESCE($4, status),
                    updated_at = now()
              WHERE tenant_id = $1 AND user_id = $2
            RETURNING tenant_id, user_id, role, status, joined_at
         )
         SELECT u.user_id, usr.email, usr.display_name, u.role, u.status, u.joined_at
           FROM updated u
           JOIN users usr ON usr.id = u.user_id",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(b.role.as_deref())
    .bind(b.status.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (user_id, email, display_name, role, status, joined_at) = row.ok_or(ApiError::NotFound)?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "tenant_membership.patch",
        "user",
        user_id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(MembershipDto {
        user_id,
        email,
        display_name,
        role,
        status,
        joined_at,
    }))
}

#[derive(Serialize)]
pub struct FileAssetSummaryDto {
    pub asset_id: Uuid,
    pub owner_user_id: Uuid,
    pub content_type: String,
    pub size_bytes: i64,
    pub linked_entity_type: Option<String>,
    pub linked_entity_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
pub struct FileAssetListResponse {
    pub assets: Vec<FileAssetSummaryDto>,
}

async fn list_file_assets(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<FileAssetListResponse>, ApiError> {
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = crate::db::file_assets::list_for_tenant(&mut *tx, tenant_id, 200)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let assets = rows
        .into_iter()
        .map(|r| FileAssetSummaryDto {
            asset_id: r.id,
            owner_user_id: r.owner_user_id,
            content_type: r.content_type,
            size_bytes: r.size_bytes,
            linked_entity_type: r.linked_entity_type,
            linked_entity_id: r.linked_entity_id,
            created_at: r.created_at,
        })
        .collect();
    Ok(Json(FileAssetListResponse { assets }))
}

#[derive(Serialize)]
pub struct TenantDto {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub status: String,
    pub recording_default: bool,
    pub recording_retention_days: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

async fn get_tenant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<TenantDto>, ApiError> {
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<(
        Uuid,
        String,
        String,
        String,
        bool,
        i32,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT id, slug, name, status, recording_default, recording_retention_days, created_at
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let (id, slug, name, status, recording_default, recording_retention_days, created_at) =
        row.ok_or(ApiError::NotFound)?;
    Ok(Json(TenantDto {
        id,
        slug,
        name,
        status,
        recording_default,
        recording_retention_days,
        created_at,
    }))
}

#[derive(Serialize)]
pub struct MembershipDto {
    pub user_id: Uuid,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub role: String,
    pub status: String,
    pub joined_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
pub struct MembershipListResponse {
    pub memberships: Vec<MembershipDto>,
}

async fn list_memberships(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MembershipListResponse>, ApiError> {
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(
        Uuid,
        Option<String>,
        Option<String>,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT tm.user_id, u.email, u.display_name, tm.role, tm.status, tm.joined_at
           FROM tenant_memberships tm
           JOIN users u ON u.id = tm.user_id
          WHERE tm.tenant_id = $1
          ORDER BY tm.joined_at ASC",
    )
    .bind(tenant_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let memberships = rows
        .into_iter()
        .map(
            |(user_id, email, display_name, role, status, joined_at)| MembershipDto {
                user_id,
                email,
                display_name,
                role,
                status,
                joined_at,
            },
        )
        .collect();
    Ok(Json(MembershipListResponse { memberships }))
}

async fn list_audit(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AuditQuery>,
) -> Result<Json<AuditListResponse>, ApiError> {
    // Authorize: must be platform admin OR tenant org_admin.
    let is_admin = ctx.is_platform_admin
        || matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin));
    if !is_admin {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);

    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = db::audit::list_for_tenant(&mut *tx, tenant_id, limit, q.before)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let events = rows
        .into_iter()
        .map(|r| AuditEventDto {
            id: r.id,
            actor_user_id: r.actor_user_id,
            actor_email: r.actor_email,
            actor_display_name: r.actor_display_name,
            action: r.action,
            resource_type: r.resource_type,
            resource_id: r.resource_id,
            metadata: r.metadata,
            occurred_at: r.occurred_at,
        })
        .collect();
    Ok(Json(AuditListResponse { events }))
}
