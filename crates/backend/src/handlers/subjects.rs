// crates/backend/src/handlers/subjects.rs
//! `GET /v1/subjects` — any member lists their organization's subjects.
//! `POST /v1/subjects` — organization admins and teachers create one
//! (idempotent on the case-insensitive name).

use axum::extract::{Extension, State};
use axum::{routing, Json, Router};
use serde::Deserialize;
use sqlx::PgPool;

use crate::context::RequestContext;
use crate::db;
use crate::db::subjects::SubjectRow;
use crate::error::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct CreateSubject {
    pub name: String,
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/subjects", routing::get(list).post(create))
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route("/v1/subjects", routing::get(list_t).post(create_t))
        .with_state(TestState { pool })
}

async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<SubjectRow>>, ApiError> {
    list_inner(&state.pool, &ctx).await
}

async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateSubject>,
) -> Result<Json<SubjectRow>, ApiError> {
    create_inner(&state.pool, &ctx, body).await
}

async fn list_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<SubjectRow>>, ApiError> {
    list_inner(&state.pool, &ctx).await
}

async fn create_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateSubject>,
) -> Result<Json<SubjectRow>, ApiError> {
    create_inner(&state.pool, &ctx, body).await
}

async fn list_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<Vec<SubjectRow>>, ApiError> {
    let tenant_id = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = db::subjects::list(&mut tx, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows))
}

async fn create_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    body: CreateSubject,
) -> Result<Json<SubjectRow>, ApiError> {
    if !ctx.can_teach() {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let name =
        crate::services::sanitize::clean_text(&body.name, crate::services::validate::MAX_NAME_LEN);
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("invalid_subject_name".into()));
    }
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = db::subjects::create_or_get(&mut tx, tenant_id, name, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "subject.create",
        "subject",
        row.id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(row))
}
