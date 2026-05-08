// crates/backend/src/handlers/enrollments.rs
use axum::extract::{Extension, Path, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

#[derive(Deserialize)]
pub struct CreateCode {
    pub max_uses: Option<i32>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Serialize)]
pub struct CodeCreatedDto {
    pub id: Uuid,
    pub code: String,
    pub max_uses: Option<i32>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Serialize)]
pub struct CodeSummaryDto {
    pub id: Uuid,
    pub last4: String,
    pub max_uses: Option<i32>,
    pub uses: i32,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Deserialize)]
pub struct RedeemCode {
    pub code: String,
}
#[derive(Serialize)]
pub struct RedeemedDto {
    pub course_id: Uuid,
    pub course_title: String,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/courses/:cid/codes",
            routing::post(create_code).get(list_codes),
        )
        .route("/v1/courses/:cid/codes/:codeid", routing::delete(revoke_code))
        .route("/v1/codes/redeem", routing::post(redeem))
}

#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route(
            "/v1/courses/:cid/codes",
            routing::post(create_code_t).get(list_codes_t),
        )
        .route("/v1/courses/:cid/codes/:codeid", routing::delete(revoke_code_t))
        .route("/v1/codes/redeem", routing::post(redeem_t))
        .with_state(TestState { pool })
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

fn is_org_admin(ctx: &RequestContext) -> bool {
    matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin))
}

// Production handlers
async fn create_code(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
    Json(b): Json<CreateCode>,
) -> Result<Json<CodeCreatedDto>, ApiError> {
    create_code_inner(&s.pool, &ctx, cid, b).await
}
async fn list_codes(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
) -> Result<Json<Vec<CodeSummaryDto>>, ApiError> {
    list_codes_inner(&s.pool, &ctx, cid).await
}
async fn revoke_code(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((cid, codeid)): Path<(Uuid, Uuid)>,
) -> Result<axum::http::StatusCode, ApiError> {
    revoke_code_inner(&s.pool, &ctx, cid, codeid).await
}
async fn redeem(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<RedeemCode>,
) -> Result<Json<RedeemedDto>, ApiError> {
    redeem_inner(&s.pool, &ctx, b).await
}

// Test mirrors
async fn create_code_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
    Json(b): Json<CreateCode>,
) -> Result<Json<CodeCreatedDto>, ApiError> {
    create_code_inner(&s.pool, &ctx, cid, b).await
}
async fn list_codes_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
) -> Result<Json<Vec<CodeSummaryDto>>, ApiError> {
    list_codes_inner(&s.pool, &ctx, cid).await
}
async fn revoke_code_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path((cid, codeid)): Path<(Uuid, Uuid)>,
) -> Result<axum::http::StatusCode, ApiError> {
    revoke_code_inner(&s.pool, &ctx, cid, codeid).await
}
async fn redeem_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<RedeemCode>,
) -> Result<Json<RedeemedDto>, ApiError> {
    redeem_inner(&s.pool, &ctx, b).await
}

// Inner logic
async fn create_code_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    course_id: Uuid,
    b: CreateCode,
) -> Result<Json<CodeCreatedDto>, ApiError> {
    let allowed = db::courses::caller_can_admin_course(pool, course_id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut last_err: Option<sqlx::Error> = None;
    for _ in 0..5 {
        let code = db::enrollments::generate_code();
        match db::enrollments::insert_code(
            &mut tx,
            tenant_id,
            course_id,
            &code,
            b.max_uses,
            b.expires_at,
            ctx.user_id,
        )
        .await
        {
            Ok(id) => {
                db::audit::emit_audit_event(&mut tx, tenant_id, ctx.user_id,
                    "enrollment_code.create", "enrollment_code", id, None)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
                tx.commit()
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
                return Ok(Json(CodeCreatedDto {
                    id,
                    code,
                    max_uses: b.max_uses,
                    expires_at: b.expires_at,
                }));
            }
            Err(sqlx::Error::Database(dbe)) if dbe.is_unique_violation() => {
                last_err = Some(sqlx::Error::Database(dbe));
                continue;
            }
            Err(e) => return Err(ApiError::Internal(e.to_string())),
        }
    }
    Err(ApiError::Internal(format!(
        "could not generate unique code after 5 retries: {:?}",
        last_err
    )))
}

async fn list_codes_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    course_id: Uuid,
) -> Result<Json<Vec<CodeSummaryDto>>, ApiError> {
    let allowed = db::courses::caller_can_admin_course(pool, course_id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    let rows = db::enrollments::list_codes_for_course(pool, course_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let dtos = rows
        .into_iter()
        .map(|(id, code, max_uses, uses, expires_at)| CodeSummaryDto {
            id,
            last4: code.chars().rev().take(4).collect::<String>().chars().rev().collect(),
            max_uses,
            uses,
            expires_at,
        })
        .collect();
    Ok(Json(dtos))
}

async fn revoke_code_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    course_id: Uuid,
    code_id: Uuid,
) -> Result<axum::http::StatusCode, ApiError> {
    let allowed = db::courses::caller_can_admin_course(pool, course_id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let ok = db::enrollments::revoke_code(&mut tx, code_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !ok {
        return Err(ApiError::NotFound);
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn redeem_inner(
    pool: &PgPool,
    _ctx_unused_for_pre_lookup: &RequestContext,
    b: RedeemCode,
) -> Result<Json<RedeemedDto>, ApiError> {
    // Bypass-RLS lookup
    let looked_up = db::enrollments::lookup_code_bypass_rls(pool, &b.code)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::EnrollmentCodeInvalid)?;

    if let Some(exp) = looked_up.expires_at {
        if exp <= chrono::Utc::now() {
            return Err(ApiError::EnrollmentCodeInvalid);
        }
    }
    if let Some(max) = looked_up.max_uses {
        if looked_up.uses >= max {
            return Err(ApiError::EnrollmentCodeInvalid);
        }
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(looked_up.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let row = db::enrollments::lock_code_for_redeem(&mut tx, looked_up.code_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::EnrollmentCodeInvalid)?;
    let (max_uses, uses, expires_at) = row;
    if let Some(exp) = expires_at {
        if exp <= chrono::Utc::now() {
            return Err(ApiError::EnrollmentCodeInvalid);
        }
    }
    if let Some(m) = max_uses {
        if uses >= m {
            return Err(ApiError::EnrollmentCodeInvalid);
        }
    }

    db::enrollments::increment_uses(&mut tx, looked_up.code_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::enrollments::ensure_tenant_membership_student(&mut tx, looked_up.tenant_id, _ctx_unused_for_pre_lookup.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::enrollments::ensure_course_membership_student(
        &mut tx,
        looked_up.course_id,
        _ctx_unused_for_pre_lookup.user_id,
        looked_up.tenant_id,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::audit::emit_audit_event(&mut tx, looked_up.tenant_id, _ctx_unused_for_pre_lookup.user_id,
        "enrollment_code.redeem", "enrollment_code", looked_up.code_id, None)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let course_title: String = sqlx::query_scalar("SELECT title FROM courses WHERE id = $1")
        .bind(looked_up.course_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(RedeemedDto {
        course_id: looked_up.course_id,
        course_title,
    }))
}
