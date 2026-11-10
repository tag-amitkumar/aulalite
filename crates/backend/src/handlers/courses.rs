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
    /// Optional subject of the caller's organization.
    #[serde(default)]
    pub subject_id: Option<Uuid>,
    /// Organization admins only: an active teacher to assign to the course.
    #[serde(default)]
    pub teacher_user_id: Option<Uuid>,
    /// `draft` (default) or `published` ("Save as draft" / "Publish").
    #[serde(default)]
    pub status: Option<String>,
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
    /// Active role on this concrete course for the caller. Workspace admins
    /// receive `None` because their organization capability is sufficient.
    pub caller_course_role: Option<String>,
    pub syllabus_md: Option<String>,
    pub grading_policy_md: Option<String>,
    /// Whether any active tenant member can self-enroll from the catalog.
    pub self_enrollment_enabled: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub subject_id: Option<Uuid>,
    pub subject_name: Option<String>,
    /// Display names of the course's active assigned teachers.
    pub teacher_names: Vec<String>,
    /// Regular class time as "HH:MM" (24h), or None when not set.
    pub class_start_time: Option<String>,
    pub class_end_time: Option<String>,
}

/// Wire format for a class time: "HH:MM", 24-hour.
pub fn format_class_time(t: chrono::NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

/// Body for setting a course's regular class time.
#[derive(Deserialize, Debug, Clone)]
pub struct ClassTimeBody {
    pub start: String,
    pub end: String,
}

/// Parse + validate a class time pair. Accepts "HH:MM" or "HH:MM:SS"; the end
/// must be strictly after the start (classes don't cross midnight).
pub fn parse_class_time(
    body: &ClassTimeBody,
) -> Result<(chrono::NaiveTime, chrono::NaiveTime), ApiError> {
    fn one(raw: &str, which: &str) -> Result<chrono::NaiveTime, ApiError> {
        let raw = raw.trim();
        chrono::NaiveTime::parse_from_str(raw, "%H:%M")
            .or_else(|_| chrono::NaiveTime::parse_from_str(raw, "%H:%M:%S"))
            .map_err(|_| ApiError::BadRequest(format!("class_time.{which} must be HH:MM")))
    }
    let start = one(&body.start, "start")?;
    let end = one(&body.end, "end")?;
    if end <= start {
        return Err(ApiError::BadRequest(
            "class_time.end must be after class_time.start".into(),
        ));
    }
    Ok((start, end))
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
            caller_course_role: None,
            syllabus_md: r.syllabus_md,
            grading_policy_md: r.grading_policy_md,
            self_enrollment_enabled: r.self_enrollment_enabled,
            created_at: r.created_at,
            subject_id: r.subject_id,
            subject_name: None,
            teacher_names: Vec::new(),
            class_start_time: r.class_start_time.map(format_class_time),
            class_end_time: r.class_end_time.map(format_class_time),
        }
    }
}

impl CourseDto {
    fn with_extras(
        mut self,
        extras: &std::collections::HashMap<Uuid, db::courses::CourseExtras>,
    ) -> Self {
        if let Some(extra) = extras.get(&self.id) {
            self.subject_name = extra.subject_name.clone();
            self.teacher_names = extra.teacher_names.clone();
        }
        self
    }
}

/// Load subject/teacher display data for `ids` in a tenant-scoped tx.
async fn load_extras(
    pool: &PgPool,
    ctx: &RequestContext,
    ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, db::courses::CourseExtras>, ApiError> {
    let Some(tenant_id) = ctx.tenant_id else {
        return Ok(Default::default());
    };
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let extras = db::courses::course_extras(&mut tx, tenant_id, ids)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(extras)
}

/// A subject reference must name a subject of the caller's own organization.
async fn require_subject_in_tenant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    subject_id: Uuid,
) -> Result<(), ApiError> {
    db::subjects::name_in_tenant(tx, tenant_id, subject_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map(|_| ())
        .ok_or_else(|| ApiError::Validation("invalid_subject".into()))
}

async fn assign_teacher(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    course_id: Uuid,
    teacher_user_id: Uuid,
) -> Result<(), ApiError> {
    match db::courses::assign_course_teacher(tx, tenant_id, course_id, teacher_user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        db::courses::AssignTeacherOutcome::Assigned => Ok(()),
        db::courses::AssignTeacherOutcome::NotATeacher => {
            Err(ApiError::Validation("invalid_teacher".into()))
        }
    }
}

/// Public-ish syllabus payload: the two markdown fields plus title/slug for
/// context. Returned by `GET /v1/courses/{id}/syllabus` for anyone who can read
/// the course.
#[derive(Serialize)]
pub struct CourseSyllabusDto {
    pub course_id: Uuid,
    pub title: String,
    pub syllabus_md: Option<String>,
    pub grading_policy_md: Option<String>,
}

/// Response of a successful duplicate: enough for the client to navigate to
/// the freshly-created draft.
#[derive(Serialize)]
pub struct DuplicateCourseDto {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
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
    // Double-Option: omitted = leave as-is, null = clear, value = set.
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub syllabus_md: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub grading_policy_md: Option<Option<String>>,
    /// Catalog self-enrollment toggle (teacher/admin only; default off).
    pub self_enrollment_enabled: Option<bool>,
    // Double-Option: omitted = leave as-is, null = clear, value = set.
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub subject_id: Option<Option<Uuid>>,
    /// Organization admins only: add an active teacher to the course.
    #[serde(default)]
    pub teacher_user_id: Option<Uuid>,
    /// Regular class time. Omitted = leave as-is, null = clear,
    /// {"start":"09:00","end":"10:00"} = set.
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub class_time: Option<Option<ClassTimeBody>>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/courses", routing::post(create).get(list))
        .route(
            "/v1/courses/{cid}/modules-with-lessons",
            routing::get(modules_with_lessons),
        )
        .route("/v1/courses/{cid}/sessions", routing::get(sessions))
        .route("/v1/courses/{cid}/members", routing::get(members))
        .route("/v1/courses/{cid}/duplicate", routing::post(duplicate))
        .route("/v1/courses/{cid}/syllabus", routing::get(syllabus))
        .route(
            "/v1/courses/{cid}",
            routing::get(get_one).patch(patch).delete(delete_one),
        )
}

#[doc(hidden)]
pub fn router_for_tests(pool: PgPool) -> Router {
    Router::new()
        .route("/v1/courses", routing::post(create_t).get(list_t))
        .route(
            "/v1/courses/{cid}/modules-with-lessons",
            routing::get(modules_with_lessons_t),
        )
        .route("/v1/courses/{cid}/sessions", routing::get(sessions_t))
        .route("/v1/courses/{cid}/members", routing::get(members_t))
        .route("/v1/courses/{cid}/duplicate", routing::post(duplicate_t))
        .route("/v1/courses/{cid}/syllabus", routing::get(syllabus_t))
        .route(
            "/v1/courses/{cid}",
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
async fn duplicate(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<DuplicateCourseDto>, ApiError> {
    duplicate_inner(&state.pool, &ctx, id).await
}
async fn syllabus(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CourseSyllabusDto>, ApiError> {
    syllabus_inner(&state.pool, &ctx, id).await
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
async fn duplicate_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<DuplicateCourseDto>, ApiError> {
    duplicate_inner(&state.pool, &ctx, id).await
}
async fn syllabus_t(
    State(state): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CourseSyllabusDto>, ApiError> {
    syllabus_inner(&state.pool, &ctx, id).await
}

// Inner logic (state-agnostic)
fn require_teacher_or_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    ctx.can_teach().then_some(()).ok_or(ApiError::Forbidden)
}

fn is_org_admin(ctx: &RequestContext) -> bool {
    ctx.can_manage_organization()
}

/// Validate + sanitize a patched title exactly as `create_inner` does, so a
/// rename cannot store a blank or oversized course name. `None` (field absent)
/// leaves the stored title untouched.
fn sanitize_title_patch(value: Option<&str>) -> Result<Option<String>, ApiError> {
    use crate::services::{sanitize, validate};

    let Some(raw) = value else {
        return Ok(None);
    };
    let validated = validate::title(raw, validate::MAX_TITLE_LEN)?;
    Ok(Some(sanitize::clean_text(
        validated,
        validate::MAX_TITLE_LEN,
    )))
}

/// Sanitize a description with the same markdown cleaner the syllabus fields
/// use. `None` (field absent) leaves the stored description untouched.
fn sanitize_description(value: Option<&str>) -> Option<String> {
    use crate::services::{sanitize, validate};

    value.map(|raw| sanitize::clean_markdown(raw, validate::MAX_BODY_LEN))
}

fn sanitize_optional_markdown_patch(value: Option<&Option<String>>) -> Option<Option<String>> {
    value.map(|maybe_raw| {
        maybe_raw.as_ref().and_then(|raw| {
            let cleaned = crate::services::sanitize::clean_markdown(
                raw,
                crate::services::validate::MAX_BODY_LEN,
            );
            (!cleaned.is_empty()).then_some(cleaned)
        })
    })
}

async fn require_can_read_course(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<(), ApiError> {
    let allowed = db::courses::caller_can_read_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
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
    let allowed = db::courses::caller_can_admin_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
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
    let status = body.status.as_deref().unwrap_or("draft");
    if !matches!(status, "draft" | "published") {
        return Err(ApiError::BadRequest("invalid status".into()));
    }
    if body.teacher_user_id.is_some() && !is_org_admin(ctx) {
        return Err(ApiError::Forbidden);
    }

    // Sanitize the title before it is slugged + stored (defense-in-depth).
    let clean_title = crate::services::sanitize::clean_text(
        &body.title,
        crate::services::validate::MAX_TITLE_LEN,
    );
    let clean_description = sanitize_description(body.description.as_deref());
    let base = slugger::slugify(&clean_title);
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
    if let Some(subject_id) = body.subject_id {
        require_subject_in_tenant(&mut tx, tenant_id, subject_id).await?;
    }

    let row = db::courses::insert_course(
        &mut tx,
        tenant_id,
        &slug,
        &clean_title,
        clean_description.as_deref(),
        ctx.user_id,
        body.subject_id,
        status,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    db::courses::insert_owner_membership(&mut tx, row.id, ctx.user_id, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if let Some(teacher_user_id) = body.teacher_user_id {
        if teacher_user_id != ctx.user_id {
            assign_teacher(&mut tx, tenant_id, row.id, teacher_user_id).await?;
        }
    }

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.create",
        "course",
        row.id,
        Some(serde_json::json!({ "status": status })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    let extras = db::courses::course_extras(&mut tx, tenant_id, &[row.id])
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Outbound webhook, best-effort and AFTER the commit: `emit_event` opens
    // its own tenant-GUC transaction, and a subscriber problem must never fail
    // course creation.
    if let Err(e) = crate::services::webhook_delivery::emit_event(
        pool,
        tenant_id,
        "course.created",
        serde_json::json!({
            "course_id": row.id,
            "slug": row.slug,
            "title": row.title,
            "status": row.status,
            "created_at": row.created_at,
        }),
    )
    .await
    {
        tracing::warn!(error = %e, course_id = %row.id, "course webhook enqueue failed");
    }

    Ok(Json(CourseDto::from(row).with_extras(&extras)))
}

async fn list_inner(pool: &PgPool, ctx: &RequestContext) -> Result<Json<Vec<CourseDto>>, ApiError> {
    let rows = db::courses::list_for_caller(pool, ctx.user_id, ctx.tenant_id, is_org_admin(ctx))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.course.id).collect();
    let extras = load_extras(pool, ctx, &ids).await?;
    Ok(Json(
        rows.into_iter()
            .map(|row| {
                let mut dto = CourseDto::from(row.course).with_extras(&extras);
                dto.caller_course_role = row.caller_course_role;
                dto
            })
            .collect(),
    ))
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
    let extras = load_extras(pool, ctx, &[id]).await?;
    Ok(Json(CourseDto::from(row).with_extras(&extras)))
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
    let mut rows = db::course_detail::outline(&mut tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Server-side enforcement of drip/prerequisite gating. The lock-state
    // endpoint drives the UI's 🔒 rendering, but a student hitting the API
    // directly must not receive locked lesson CONTENT either. Staff keep full
    // visibility; learners get titles/order (so outlines and lock reasons
    // still render) with bodies and media stripped.
    let is_staff = db::courses::caller_can_staff_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !is_staff {
        let locks = db::lessons::course_lock_state_for_user(&mut tx, id, ctx.user_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let locked: std::collections::HashSet<Uuid> = locks
            .into_iter()
            .filter(|s| s.locked)
            .map(|s| s.lesson_id)
            .collect();
        if !locked.is_empty() {
            for module in rows.iter_mut() {
                for lesson in module.lessons.iter_mut() {
                    if locked.contains(&lesson.id) {
                        lesson.body_md = None;
                        lesson.video_asset_id = None;
                        lesson.live_session_id = None;
                    }
                }
            }
        }
    }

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
    let allowed = db::courses::caller_can_admin_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    if body.teacher_user_id.is_some() && !is_org_admin(ctx) {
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

    let title = sanitize_title_patch(body.title.as_deref())?;
    let description = sanitize_description(body.description.as_deref());
    let syllabus_md = sanitize_optional_markdown_patch(body.syllabus_md.as_ref());
    let grading_policy_md = sanitize_optional_markdown_patch(body.grading_policy_md.as_ref());
    let class_time = match &body.class_time {
        None => None,
        Some(None) => Some(None),
        Some(Some(t)) => Some(Some(parse_class_time(t)?)),
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::set_request_guc(&mut tx, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if let Some(Some(subject_id)) = body.subject_id {
        require_subject_in_tenant(&mut tx, tenant_id, subject_id).await?;
    }
    let updated = db::courses::update_course(
        &mut tx,
        id,
        db::courses::UpdateCourse {
            title: title.as_deref(),
            description: description.as_deref(),
            status: body.status.as_deref(),
            cover_asset_id: body.cover_asset_id,
            // Map Option<Option<String>> -> Option<Option<&str>> per element.
            syllabus_md: syllabus_md.as_ref().map(|o| o.as_deref()),
            grading_policy_md: grading_policy_md.as_ref().map(|o| o.as_deref()),
            self_enrollment_enabled: body.self_enrollment_enabled,
            subject_id: body.subject_id,
            class_time,
        },
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or(ApiError::CourseNotFound)?;
    if let Some(teacher_user_id) = body.teacher_user_id {
        assign_teacher(&mut tx, tenant_id, id, teacher_user_id).await?;
    }

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.update",
        "course",
        id,
        body.status
            .as_deref()
            .map(|status| serde_json::json!({ "status": status })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    let extras = db::courses::course_extras(&mut tx, tenant_id, &[id])
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(CourseDto::from(updated).with_extras(&extras)))
}

async fn delete_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<axum::http::StatusCode, ApiError> {
    let allowed = db::courses::caller_can_admin_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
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

/// Deep-copy a course into a new draft. Staff/org-admin only. The new course
/// is owned by the caller; its title is "<original> (copy)" with a deduped
/// slug. Modules, lessons, assignments, quizzes (+ questions) carry over;
/// enrollments/submissions/grades/attempts are reset (none copied).
async fn duplicate_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<DuplicateCourseDto>, ApiError> {
    // Staff (owner/teacher/TA) or org-admin on THIS course may duplicate it.
    let allowed = db::courses::caller_can_staff_course(
        pool,
        id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("user has no active tenant".into()))?;

    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Re-read the source under the tx so we have the original title (and to
    // confirm it lives in the active tenant under RLS).
    let source = db::courses::fetch_course(&mut *tx, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::CourseNotFound)?;
    if source.tenant_id != tenant_id {
        return Err(ApiError::CourseNotFound);
    }

    let new_title = format!("{} (copy)", source.title);
    let base = slugger::slugify(&new_title);
    let base = if base.is_empty() {
        slugger::slugify(&format!("{} copy", source.slug))
    } else {
        base
    };
    let existing: Vec<String> =
        sqlx::query_scalar("SELECT slug FROM courses WHERE tenant_id = $1 AND slug LIKE $2")
            .bind(tenant_id)
            .bind(format!("{base}%"))
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    let new_slug = slugger::dedup(&base, &existing);

    let new_course =
        db::courses::duplicate_course(&mut tx, tenant_id, id, &new_slug, &new_title, ctx.user_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;

    // The caller becomes the teacher on the copy so it shows up in their list.
    db::courses::insert_owner_membership(&mut tx, new_course.id, ctx.user_id, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "course.duplicate",
        "course",
        new_course.id,
        Some(serde_json::json!({ "source_course_id": id })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(DuplicateCourseDto {
        id: new_course.id,
        slug: new_course.slug,
        title: new_course.title,
    }))
}

/// Course syllabus (syllabus_md + grading_policy_md). Readable by anyone who
/// can read the course (students included), so they can see the policy without
/// staff access.
async fn syllabus_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<Json<CourseSyllabusDto>, ApiError> {
    require_can_read_course_detail(pool, ctx, id).await?;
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
    Ok(Json(CourseSyllabusDto {
        course_id: row.id,
        title: row.title,
        syllabus_md: row.syllabus_md,
        grading_policy_md: row.grading_policy_md,
    }))
}

#[cfg(test)]
mod tests {
    use super::{sanitize_description, sanitize_title_patch};

    #[test]
    fn title_patch_rejects_blank_and_trims() {
        let absent = sanitize_title_patch(None).expect("absent title is fine");
        assert_eq!(absent, None);

        let renamed = sanitize_title_patch(Some("  Algebra  "));
        assert_eq!(renamed.expect("valid title"), Some("Algebra".to_string()));

        // A blank rename is a 422, not a silently blanked course name.
        assert!(sanitize_title_patch(Some("   ")).is_err());
        let long = "x".repeat(crate::services::validate::MAX_TITLE_LEN + 1);
        assert!(sanitize_title_patch(Some(long.as_str())).is_err());
    }

    #[test]
    fn description_patch_strips_dangerous_html() {
        let dirty = "hi <script>alert(1)</script>";
        assert_eq!(sanitize_description(Some(dirty)), Some("hi".to_string()));
        assert_eq!(sanitize_description(None), None);
    }
}

#[cfg(test)]
mod class_time_tests {
    use super::{format_class_time, parse_class_time, ClassTimeBody, PatchCourse};

    fn body(start: &str, end: &str) -> ClassTimeBody {
        ClassTimeBody {
            start: start.into(),
            end: end.into(),
        }
    }

    #[test]
    fn class_time_parses_and_round_trips() {
        let (s, e) = parse_class_time(&body("09:00", "10:30:00")).unwrap();
        assert_eq!(format_class_time(s), "09:00");
        assert_eq!(format_class_time(e), "10:30");
    }

    #[test]
    fn class_time_rejects_bad_input() {
        assert!(parse_class_time(&body("10:00", "10:00")).is_err());
        assert!(parse_class_time(&body("11:00", "10:00")).is_err());
        assert!(parse_class_time(&body("9am", "10:00")).is_err());
        assert!(parse_class_time(&body("24:00", "25:00")).is_err());
    }

    #[test]
    fn class_time_patch_distinguishes_omitted_null_and_set() {
        let omitted: PatchCourse = serde_json::from_str("{}").unwrap();
        assert!(omitted.class_time.is_none());
        let cleared: PatchCourse = serde_json::from_str(r#"{"class_time":null}"#).unwrap();
        assert!(matches!(cleared.class_time, Some(None)));
        let set: PatchCourse =
            serde_json::from_str(r#"{"class_time":{"start":"08:00","end":"09:00"}}"#).unwrap();
        assert!(matches!(set.class_time, Some(Some(_))));
    }
}
