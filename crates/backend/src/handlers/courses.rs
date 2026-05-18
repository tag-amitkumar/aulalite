// crates/backend/src/handlers/courses.rs
use axum::extract::{Extension, Path, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::slugger;
use crate::AppState;

#[derive(Deserialize)]
pub struct CreateCourse {
    pub title: String,
    pub description: Option<String>,
}

#[derive(Serialize)]
pub struct CourseDto {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub cover_asset_id: Option<Uuid>,
    pub owner_user_id: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<db::courses::CourseRow> for CourseDto {
    fn from(r: db::courses::CourseRow) -> Self {
        Self {
            id: r.id,
            slug: r.slug,
            title: r.title,
            description: r.description,
            status: r.status,
            cover_asset_id: r.cover_asset_id,
            owner_user_id: r.owner_user_id,
            created_at: r.created_at,
        }
    }
}

#[derive(Serialize)]
pub struct LessonDetailDto {
    pub id: Uuid,
    pub course_id: Uuid,
    pub module_id: Uuid,
    #[serde(rename = "type")]
    pub type_: String,
    pub title: String,
    pub body_md: Option<String>,
    pub video_asset_id: Option<Uuid>,
    pub live_session_id: Option<Uuid>,
    pub sort_order: i32,
}

impl From<db::course_detail::LessonRow> for LessonDetailDto {
    fn from(r: db::course_detail::LessonRow) -> Self {
        Self {
            id: r.id,
            course_id: r.course_id,
            module_id: r.module_id,
            type_: r.r#type,
            title: r.title,
            body_md: r.body_md,
            video_asset_id: r.video_asset_id,
            live_session_id: r.live_session_id,
            sort_order: r.sort_order,
        }
    }
}

#[derive(Serialize)]
pub struct ModuleWithLessonsDto {
    pub id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub sort_order: i32,
    pub lessons: Vec<LessonDetailDto>,
}

impl From<db::course_detail::ModuleWithLessonsRow> for ModuleWithLessonsDto {
    fn from(r: db::course_detail::ModuleWithLessonsRow) -> Self {
        Self {
            id: r.id,
            course_id: r.course_id,
            title: r.title,
            sort_order: r.sort_order,
            lessons: r.lessons.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
pub struct CourseMemberDto {
    pub user_id: Uuid,
    pub display_name: Option<String>,
    pub email: String,
    pub role: String,
    pub status: String,
}

impl From<db::course_detail::MemberRow> for CourseMemberDto {
    fn from(r: db::course_detail::MemberRow) -> Self {
        Self {
            user_id: r.user_id,
            display_name: r.display_name,
            email: r.email,
            role: r.role,
            status: r.status,
        }
    }
}

#[derive(Serialize)]
pub struct CourseSessionDto {
    pub session_id: Uuid,
    pub course_id: Uuid,
    pub course_title: String,
    pub course_slug: String,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub status: String,
    pub diverged: bool,
}

impl From<db::course_detail::SessionRow> for CourseSessionDto {
    fn from(r: db::course_detail::SessionRow) -> Self {
        Self {
            session_id: r.session_id,
            course_id: r.course_id,
            course_title: r.course_title,
            course_slug: r.course_slug,
            title: r.title,
            starts_at: r.starts_at,
            duration_minutes: r.duration_minutes,
            status: r.status,
            diverged: r.diverged,
        }
    }
}

#[derive(Deserialize, Default)]
pub struct PatchCourse {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub cover_asset_id: Option<Option<Uuid>>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/courses", routing::post(create).get(list))
        .route(
            "/v1/courses/:cid/modules-with-lessons",
            routing::get(modules_with_lessons),
        )
        .route("/v1/courses/:cid/sessions", routing::get(sessions))
        .route("/v1/courses/:cid/members", routing::get(members))
        .route(
            "/v1/courses/:cid",
            routing::get(get_one).patch(patch).delete(delete_one),
        )
}

#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route("/v1/courses", routing::post(create_t).get(list_t))
        .route(
            "/v1/courses/:cid/modules-with-lessons",
            routing::get(modules_with_lessons_t),
        )
        .route("/v1/courses/:cid/sessions", routing::get(sessions_t))
        .route("/v1/courses/:cid/members", routing::get(members_t))
        .route(
            "/v1/courses/:cid",
            routing::get(get_one_t).patch(patch_t).delete(delete_one_t),
        )
        .with_state(TestState { pool })
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

// Production handlers
async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateCourse>,
) -> Result<Json<CourseDto>, ApiError> {
    create_inner(&state.pool, &ctx, body).await
}
async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<CourseDto>>, ApiError> {
    list_inner(&state.pool, &ctx).await
}
async fn get_one(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CourseDto>, ApiError> {
    get_one_inner(&state.pool, &ctx, id).await
}
async fn modules_with_lessons(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<ModuleWithLessonsDto>>, ApiError> {
    modules_with_lessons_inner(&state.pool, &ctx, id).await
}
async fn sessions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<CourseSessionDto>>, ApiError> {
    sessions_inner(&state.pool, &ctx, id).await
}
async fn members(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<CourseMemberDto>>, ApiError> {
    members_inner(&state.pool, &ctx, id).await
}
async fn patch(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchCourse>,
) -> Result<Json<CourseDto>, ApiError> {
    patch_inner(&state.pool, &ctx, id, body).await
}
async fn delete_one(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    delete_inner(&state.pool, &ctx, id).await
}

// Test mirrors
async fn create_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateCourse>,
) -> Result<Json<CourseDto>, ApiError> {
    create_inner(&state.pool, &ctx, body).await
}
async fn list_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<CourseDto>>, ApiError> {
    list_inner(&state.pool, &ctx).await
}
async fn get_one_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CourseDto>, ApiError> {
    get_one_inner(&state.pool, &ctx, id).await
}
async fn modules_with_lessons_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<ModuleWithLessonsDto>>, ApiError> {
    modules_with_lessons_inner(&state.pool, &ctx, id).await
}
async fn sessions_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<CourseSessionDto>>, ApiError> {
    sessions_inner(&state.pool, &ctx, id).await
}
async fn members_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<CourseMemberDto>>, ApiError> {
    members_inner(&state.pool, &ctx, id).await
}
async fn patch_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchCourse>,
) -> Result<Json<CourseDto>, ApiError> {
    patch_inner(&state.pool, &ctx, id, body).await
}
async fn delete_one_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    delete_inner(&state.pool, &ctx, id).await
}

// Inner logic (state-agnostic)
fn require_teacher_or_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    use core_types::TenantRole::*;
    match ctx.tenant_role {
        Some(OrgAdmin) | Some(Teacher) => Ok(()),
        _ => Err(ApiError::Forbidden),
    }
}

fn is_org_admin(ctx: &RequestContext) -> bool {
    matches!(ctx.tenant_role, Some(core_types::TenantRole::OrgAdmin))
}

async fn require_can_read_course(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<(), ApiError> {
    let allowed = db::courses::caller_can_read_course(pool, id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::CourseNotFound);
    }
    Ok(())
}

async fn require_course_in_active_tenant(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<db::courses::CourseRow, ApiError> {
    let tenant_id = ctx.tenant_id.ok_or(ApiError::CourseNotFound)?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = db::courses::fetch_course(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::CourseNotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if row.tenant_id != tenant_id {
        return Err(ApiError::CourseNotFound);
    }
    Ok(row)
}

async fn require_can_read_course_detail(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<(), ApiError> {
    require_course_in_active_tenant(pool, ctx, id).await?;
    require_can_read_course(pool, ctx, id).await
}

async fn require_can_admin_course_detail(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<(), ApiError> {
    require_course_in_active_tenant(pool, ctx, id).await?;
    let allowed = db::courses::caller_can_admin_course(pool, id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

async fn create_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    body: CreateCourse,
) -> Result<Json<CourseDto>, ApiError> {
    require_teacher_or_admin(ctx)?;
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("user has no active tenant".into()))?;

    let base = slugger::slugify(&body.title);
    if base.is_empty() {
        return Err(ApiError::BadRequest("title produces empty slug".into()));
    }
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let existing: Vec<String> =
        sqlx::query_scalar("SELECT slug FROM courses WHERE tenant_id = $1 AND slug LIKE $2")
            .bind(tenant_id)
            .bind(format!("{base}%"))
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    let slug = slugger::dedup(&base, &existing);

    let row = db::courses::insert_course(
        &mut tx,
        tenant_id,
        &slug,
        &body.title,
        body.description.as_deref(),
        ctx.user_id,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    db::courses::insert_owner_membership(&mut tx, row.id, ctx.user_id, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.create",
        "course",
        row.id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(row.into()))
}

async fn list_inner(pool: &PgPool, ctx: &RequestContext) -> Result<Json<Vec<CourseDto>>, ApiError> {
    let rows = db::courses::list_for_caller(pool, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn get_one_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<CourseDto>, ApiError> {
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = db::courses::fetch_course(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::CourseNotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    require_can_read_course(pool, ctx, id).await?;
    Ok(Json(row.into()))
}

async fn modules_with_lessons_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<Vec<ModuleWithLessonsDto>>, ApiError> {
    require_can_read_course_detail(pool, ctx, id).await?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = db::course_detail::outline(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn sessions_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<Vec<CourseSessionDto>>, ApiError> {
    require_can_read_course_detail(pool, ctx, id).await?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = db::course_detail::sessions(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn members_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<Vec<CourseMemberDto>>, ApiError> {
    require_can_admin_course_detail(pool, ctx, id).await?;
    let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows = db::course_detail::members(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn patch_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
    body: PatchCourse,
) -> Result<Json<CourseDto>, ApiError> {
    let allowed = db::courses::caller_can_admin_course(pool, id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }

    if let Some(new_status) = &body.status {
        let mut tx = db::begin_with_context(pool, ctx.user_id, ctx.tenant_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let row = db::courses::fetch_course(&mut *tx, id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .ok_or(ApiError::CourseNotFound)?;
        tx.commit()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if !db::courses::is_valid_status_transition(&row.status, new_status) {
            return Err(ApiError::BadRequest(format!(
                "invalid status transition {} -> {}",
                row.status, new_status
            )));
        }
    }

    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("user has no active tenant".into()))?;

    if let Some(Some(asset_id)) = body.cover_asset_id {
        let mut asset_tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let asset = db::file_assets::fetch(&mut *asset_tx, asset_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .ok_or(ApiError::FileAssetNotFound)?;
        asset_tx
            .commit()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if asset.tenant_id != tenant_id {
            return Err(ApiError::FileAssetNotFound);
        }
        if asset.status != "available" {
            return Err(ApiError::BadRequest(format!(
                "asset is in status '{}'; must be 'available'",
                asset.status
            )));
        }
        let valid_link = asset.linked_entity_type.as_deref() == Some("course")
            && asset.linked_entity_id == Some(id);
        if !valid_link {
            return Err(ApiError::BadRequest(
                "asset is not linked to this course".into(),
            ));
        }
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let updated = db::courses::update_course(
        &mut tx,
        id,
        body.title.as_deref(),
        body.description.as_deref(),
        body.status.as_deref(),
        body.cover_asset_id,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or(ApiError::CourseNotFound)?;

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.update",
        "course",
        id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(updated.into()))
}

async fn delete_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<axum::http::StatusCode, ApiError> {
    let allowed = db::courses::caller_can_admin_course(pool, id, ctx.user_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }

    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("user has no active tenant".into()))?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let deleted = db::courses::delete_course(&mut tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !deleted {
        return Err(ApiError::CourseNotFound);
    }
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.delete",
        "course",
        id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
