use axum::Extension;
use axum::Json;
use serde::Serialize;

use crate::context::RequestContext;
use crate::error::ApiError;

#[derive(Serialize)]
pub struct MeResponse {
    pub user_id: uuid::Uuid,
    pub firebase_uid: String,
    pub email: String,
    pub display_name: Option<String>,
    pub tenant_id: Option<uuid::Uuid>,
    pub tenant_role: Option<core_types::TenantRole>,
    pub is_platform_admin: bool,
}

pub async fn me(Extension(ctx): Extension<RequestContext>) -> Result<Json<MeResponse>, ApiError> {
    Ok(Json(MeResponse {
        user_id: ctx.user_id,
        firebase_uid: ctx.firebase_uid,
        email: ctx.email,
        display_name: ctx.display_name,
        tenant_id: ctx.tenant_id,
        tenant_role: ctx.tenant_role,
        is_platform_admin: ctx.is_platform_admin,
    }))
}
