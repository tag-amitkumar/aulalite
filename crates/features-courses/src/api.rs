// crates/features-courses/src/api.rs
//! Tiny HTTP helper. The Firebase ID token is read from a context provider
//! that the auth flow sets at sign-in. The base URL defaults to "" so
//! paths like "/v1/courses" hit same-origin (works for `dx serve` and Dokploy).

use serde::{de::DeserializeOwned, Serialize};

#[derive(Debug, Clone, PartialEq)]
pub struct ApiContext {
    pub base_url: String,
    pub id_token: String,
}

#[derive(Debug)]
pub enum ApiError {
    Network(String),
    Status(u16, String),
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(msg) => write!(f, "network: {msg}"),
            ApiError::Status(code, body) => write!(f, "status {code}: {body}"),
            ApiError::Decode(msg) => write!(f, "decode: {msg}"),
        }
    }
}

/// Callback the shell registers at boot. On 401, fetch_json calls this to
/// get a fresh token. If this returns Err the wrapper signs the user out.
pub type RefreshFn = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>>>>,
>;

thread_local! {
    static REFRESH: std::cell::RefCell<Option<RefreshFn>> = std::cell::RefCell::new(None);
}

pub fn set_refresh_fn(f: RefreshFn) {
    REFRESH.with(|r| *r.borrow_mut() = Some(f));
}

fn try_refresh() -> Option<RefreshFn> {
    REFRESH.with(|r| r.borrow().clone())
}

#[cfg(target_arch = "wasm32")]
mod web_impl {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    async fn do_fetch<T: DeserializeOwned>(
        cx: &ApiContext,
        method: &str,
        path: &str,
        body_str: Option<String>,
    ) -> Result<T, ApiError> {
        let window = web_sys::window().ok_or_else(|| ApiError::Network("no window".into()))?;
        let opts = web_sys::RequestInit::new();
        opts.set_method(method);
        if let Some(b) = body_str {
            opts.set_body(&b.into());
        }
        let url = format!("{}{}", cx.base_url, path);
        let req = web_sys::Request::new_with_str_and_init(&url, &opts)
            .map_err(|e| ApiError::Network(format!("{e:?}")))?;
        let headers = req.headers();
        let _ = headers.set("content-type", "application/json");
        if !cx.id_token.is_empty() {
            let _ = headers.set("authorization", &format!("Bearer {}", cx.id_token));
        }
        let resp_value = JsFuture::from(window.fetch_with_request(&req))
            .await
            .map_err(|e| ApiError::Network(format!("{e:?}")))?;
        let resp: web_sys::Response = resp_value
            .dyn_into()
            .map_err(|_| ApiError::Network("not a Response".into()))?;
        let status = resp.status();
        let text = JsFuture::from(
            resp.text()
                .map_err(|e| ApiError::Network(format!("{e:?}")))?,
        )
        .await
        .map_err(|e| ApiError::Network(format!("{e:?}")))?
        .as_string()
        .unwrap_or_default();

        if !(200..300).contains(&status) {
            return Err(ApiError::Status(status as u16, text));
        }
        if text.is_empty() {
            serde_json::from_str("null").map_err(|e| ApiError::Decode(e.to_string()))
        } else {
            serde_json::from_str(&text).map_err(|e| ApiError::Decode(e.to_string()))
        }
    }

    pub async fn fetch_json<T: DeserializeOwned>(
        cx: &ApiContext,
        method: &str,
        path: &str,
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<T, ApiError> {
        let body_str = match body {
            Some(b) => Some(serde_json::to_string(b).map_err(|e| ApiError::Decode(e.to_string()))?),
            None => None,
        };

        // First attempt with whatever token ApiContext currently holds.
        match do_fetch::<T>(cx, method, path, body_str.clone()).await {
            Err(ApiError::Status(401, _)) => {
                // Try once to refresh the token and retry. If no refresher is
                // registered, surface the 401 as-is.
                let refresher = match super::try_refresh() {
                    Some(f) => f,
                    None => return Err(ApiError::Status(401, "unauthorized".into())),
                };
                let new_token = refresher().await.map_err(|e| ApiError::Status(401, e))?;
                let retried_cx = ApiContext {
                    base_url: cx.base_url.clone(),
                    id_token: new_token,
                };
                do_fetch::<T>(&retried_cx, method, path, body_str).await
            }
            other => other,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native_impl {
    use super::*;
    pub async fn fetch_json<T: DeserializeOwned>(
        _cx: &ApiContext,
        _method: &str,
        _path: &str,
        _body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<T, ApiError> {
        Err(ApiError::Network(
            "api::fetch_json only available on wasm32".into(),
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_impl::fetch_json;
#[cfg(target_arch = "wasm32")]
pub use web_impl::fetch_json;

// --- Phase 1c: assignments + submissions ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct AssignmentDto {
    pub id: String,
    pub course_id: String,
    pub lesson_id: Option<String>,
    pub title: String,
    pub instructions_md: String,
    pub grading_mode: String,
    pub max_points: Option<i32>,
    pub allow_late: bool,
    pub lock_on_submit: bool,
    pub accepts_text: bool,
    pub accepts_files: bool,
    pub release_mode: String,
    pub attachment_asset_ids: Vec<String>,
    pub due_at: Option<String>,
    pub status: String,
    pub published_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct SubmissionDto {
    pub id: String,
    pub assignment_id: String,
    pub course_id: String,
    pub student_user_id: String,
    pub status: String,
    pub text_answer: Option<String>,
    pub attachment_asset_ids: Vec<String>,
    pub submitted_at: Option<String>,
    pub is_late: bool,
    pub numeric_grade: Option<f64>,
    pub letter_grade: Option<String>,
    pub passed: Option<bool>,
    pub student_visible_feedback: Option<String>,
    pub graded_at: Option<String>,
    pub released_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn list_course_assignments(
    ctx: &ApiContext,
    course_id: &str,
    include_drafts: bool,
) -> Result<Vec<AssignmentDto>, ApiError> {
    let path = format!("/v1/courses/{course_id}/assignments?include_drafts={include_drafts}");
    fetch_json(ctx, "GET", &path, None::<&()>).await
}

pub async fn list_lesson_assignments(
    ctx: &ApiContext,
    lesson_id: &str,
) -> Result<Vec<AssignmentDto>, ApiError> {
    let path = format!("/v1/lessons/{lesson_id}/assignments");
    fetch_json(ctx, "GET", &path, None::<&()>).await
}

pub async fn get_assignment(ctx: &ApiContext, id: &str) -> Result<AssignmentDto, ApiError> {
    fetch_json(ctx, "GET", &format!("/v1/assignments/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateAssignmentBody<'a> {
    pub title: &'a str,
    pub instructions_md: &'a str,
    pub grading_mode: &'a str,
    pub max_points: Option<i32>,
    pub lesson_id: Option<&'a str>,
    pub allow_late: bool,
    pub lock_on_submit: bool,
    pub accepts_text: bool,
    pub accepts_files: bool,
    pub release_mode: &'a str,
    pub due_at: Option<&'a str>,
}

pub async fn create_assignment(
    ctx: &ApiContext,
    course_id: &str,
    body: &CreateAssignmentBody<'_>,
) -> Result<AssignmentDto, ApiError> {
    let path = format!("/v1/courses/{course_id}/assignments");
    fetch_json(ctx, "POST", &path, Some(body)).await
}

pub async fn publish_assignment(ctx: &ApiContext, id: &str) -> Result<AssignmentDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/assignments/{id}/publish"),
        None::<&()>,
    )
    .await
}

pub async fn create_or_get_submission(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<SubmissionDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/assignments/{assignment_id}/submissions"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct PatchSubmissionBody<'a> {
    pub text_answer: Option<&'a str>,
    pub attachment_asset_ids: Option<Vec<&'a str>>,
}

pub async fn patch_submission(
    ctx: &ApiContext,
    id: &str,
    body: &PatchSubmissionBody<'_>,
) -> Result<SubmissionDto, ApiError> {
    fetch_json(ctx, "PATCH", &format!("/v1/submissions/{id}"), Some(body)).await
}

pub async fn submit_submission(ctx: &ApiContext, id: &str) -> Result<SubmissionDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/submissions/{id}/submit"),
        None::<&()>,
    )
    .await
}

pub async fn list_assignment_submissions(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<Vec<SubmissionDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/assignments/{assignment_id}/submissions"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct GradeBody<'a> {
    pub numeric_grade: Option<f64>,
    pub letter_grade: Option<&'a str>,
    pub passed: Option<bool>,
    pub student_visible_feedback: Option<&'a str>,
    pub teacher_only_notes: Option<&'a str>,
}

pub async fn grade_submission(
    ctx: &ApiContext,
    id: &str,
    body: &GradeBody<'_>,
) -> Result<SubmissionDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/submissions/{id}/grade"),
        Some(body),
    )
    .await
}

pub async fn release_submission(ctx: &ApiContext, id: &str) -> Result<SubmissionDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/submissions/{id}/release"),
        None::<&()>,
    )
    .await
}

pub async fn return_submission(ctx: &ApiContext, id: &str) -> Result<SubmissionDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/submissions/{id}/return"),
        None::<&()>,
    )
    .await
}

// --- Phase 1.5: /v1/me ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct UserDto {
    pub user_id: String,
    pub firebase_uid: String,
    pub email: String,
    pub display_name: Option<String>,
    pub tenant_id: Option<String>,
    pub tenant_role: Option<String>,
    pub is_platform_admin: bool,
}

pub async fn get_me(ctx: &ApiContext) -> Result<UserDto, ApiError> {
    fetch_json(ctx, "GET", "/v1/me", None::<&()>).await
}

// --- Local-only login bypass for browser checklist testing ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct DevLoginProfileDto {
    pub name: String,
    pub email: String,
    pub display_name: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct DevLoginConfigDto {
    pub enabled: bool,
    pub profiles: Vec<DevLoginProfileDto>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct DevLoginResponseDto {
    pub id_token: String,
}

#[derive(serde::Serialize)]
pub struct DevLoginRequest<'a> {
    pub profile: &'a str,
}

pub async fn get_dev_login_config(ctx: &ApiContext) -> Result<DevLoginConfigDto, ApiError> {
    fetch_json(ctx, "GET", "/v1/dev/login/config", None::<&()>).await
}

pub async fn dev_login(ctx: &ApiContext, profile: &str) -> Result<DevLoginResponseDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        "/v1/dev/login",
        Some(&DevLoginRequest { profile }),
    )
    .await
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct LocalLoginResponse {
    pub id_token: String,
}

#[derive(serde::Serialize)]
struct LocalLoginRequest<'a> {
    email: &'a str,
    password: &'a str,
}

pub async fn local_login(
    ctx: &ApiContext,
    email: &str,
    password: &str,
) -> Result<LocalLoginResponse, String> {
    fetch_json::<LocalLoginResponse>(
        ctx,
        "POST",
        "/v1/auth/local-login",
        Some(&LocalLoginRequest { email, password }),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Dioxus hook that reads the Signal-wrapped ApiContext from context and
/// returns a fresh clone. The call is repeated each render so it stays
/// reactive inside Dioxus components.
pub fn use_api() -> ApiContext {
    use dioxus::prelude::*;
    use_context::<Signal<ApiContext>>().read().clone()
}

// --- Phase 1.5: /v1/me/courses + /v1/me/schedule ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct MyCourseDto {
    pub course_id: String,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub role: String,
    pub next_session_at: Option<String>,
}

pub async fn list_my_courses(ctx: &ApiContext) -> Result<Vec<MyCourseDto>, ApiError> {
    fetch_json(ctx, "GET", "/v1/me/courses", None::<&()>).await
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct ScheduleEntryDto {
    pub session_id: String,
    pub course_id: String,
    pub course_title: String,
    pub title: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub status: String,
}

pub async fn list_my_schedule(ctx: &ApiContext) -> Result<Vec<ScheduleEntryDto>, ApiError> {
    fetch_json(ctx, "GET", "/v1/me/schedule", None::<&()>).await
}

// --- Phase 1.5: /v1/courses CRUD ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CourseDto {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub cover_asset_id: Option<String>,
    pub owner_user_id: String,
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct LessonSummaryDto {
    pub id: String,
    pub course_id: String,
    pub module_id: String,
    #[serde(rename = "type")]
    pub r#type: String,
    pub title: String,
    pub body_md: Option<String>,
    pub video_asset_id: Option<String>,
    pub live_session_id: Option<String>,
    pub sort_order: i32,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct ModuleWithLessonsDto {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub sort_order: i32,
    pub lessons: Vec<LessonSummaryDto>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct ModuleDto {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub sort_order: i32,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CourseMemberDto {
    pub user_id: String,
    pub display_name: Option<String>,
    pub email: String,
    pub role: String,
    pub status: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CourseSessionDto {
    pub session_id: String,
    pub course_id: String,
    pub course_title: String,
    pub course_slug: String,
    pub title: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub status: String,
    pub diverged: bool,
}

pub async fn list_courses(ctx: &ApiContext) -> Result<Vec<CourseDto>, ApiError> {
    fetch_json(ctx, "GET", "/v1/courses", None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateCourseBody<'a> {
    pub title: &'a str,
    pub description: Option<&'a str>,
}

#[derive(serde::Serialize)]
pub struct PatchCourseBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_asset_id: Option<Option<&'a str>>,
}

#[derive(serde::Serialize)]
pub struct CreateModuleBody<'a> {
    pub title: &'a str,
}

#[derive(serde::Serialize)]
pub struct ReorderModulesBody {
    pub module_ids: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct CreateLessonBody<'a> {
    #[serde(rename = "type")]
    pub r#type: &'a str,
    pub title: &'a str,
    pub body_md: Option<&'a str>,
    pub live_session_id: Option<&'a str>,
}

#[derive(serde::Serialize)]
pub struct ReorderLessonsBody {
    pub lesson_ids: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct PatchAssignmentBody {
    pub attachment_asset_ids: Option<Vec<String>>,
}

#[derive(serde::Serialize)]
pub struct PatchModuleBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<&'a str>,
}

#[derive(serde::Serialize, Default)]
pub struct PatchLessonBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_md: Option<&'a str>,
    /// Double-Option so callers can distinguish "leave alone" (None) from
    /// "set to NULL" (Some(None)) — matches the backend's PatchLesson DTO.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_session_id: Option<Option<&'a str>>,
}

#[derive(serde::Serialize)]
pub struct CreateInvitationBody<'a> {
    pub email: &'a str,
    pub role: &'a str,
}

#[derive(serde::Serialize)]
pub struct CreateCodeBody {
    pub max_uses: Option<i32>,
    pub expires_at: Option<String>,
}

pub async fn create_course(
    ctx: &ApiContext,
    body: &CreateCourseBody<'_>,
) -> Result<CourseDto, ApiError> {
    fetch_json(ctx, "POST", "/v1/courses", Some(body)).await
}

pub async fn patch_course(
    ctx: &ApiContext,
    course_id: &str,
    body: &PatchCourseBody<'_>,
) -> Result<CourseDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/courses/{course_id}"),
        Some(body),
    )
    .await
}

pub async fn get_course_outline(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<ModuleWithLessonsDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/modules-with-lessons"),
        None::<&()>,
    )
    .await
}

pub async fn list_course_members(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<CourseMemberDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/members"),
        None::<&()>,
    )
    .await
}

pub async fn list_course_sessions(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<CourseSessionDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/sessions"),
        None::<&()>,
    )
    .await
}

pub async fn create_module(
    ctx: &ApiContext,
    course_id: &str,
    body: &CreateModuleBody<'_>,
) -> Result<ModuleDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/modules"),
        Some(body),
    )
    .await
}

pub async fn reorder_modules(
    ctx: &ApiContext,
    course_id: &str,
    body: &ReorderModulesBody,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/modules/reorder"),
        Some(body),
    )
    .await
}

pub async fn create_lesson(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
    body: &CreateLessonBody<'_>,
) -> Result<LessonSummaryDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/modules/{module_id}/lessons"),
        Some(body),
    )
    .await
}

pub async fn reorder_lessons(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
    body: &ReorderLessonsBody,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/modules/{module_id}/lessons/reorder"),
        Some(body),
    )
    .await
}

pub async fn patch_module(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
    body: &PatchModuleBody<'_>,
) -> Result<ModuleDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/courses/{course_id}/modules/{module_id}"),
        Some(body),
    )
    .await
}

pub async fn patch_lesson(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
    lesson_id: &str,
    body: &PatchLessonBody<'_>,
) -> Result<LessonSummaryDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/courses/{course_id}/modules/{module_id}/lessons/{lesson_id}"),
        Some(body),
    )
    .await
}

pub async fn patch_assignment(
    ctx: &ApiContext,
    assignment_id: &str,
    body: &PatchAssignmentBody,
) -> Result<AssignmentDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/assignments/{assignment_id}"),
        Some(body),
    )
    .await
}

// --- Destructive operations + assignment-unpublish ---

pub async fn delete_course(ctx: &ApiContext, course_id: &str) -> Result<(), ApiError> {
    fetch_json(ctx, "DELETE", &format!("/v1/courses/{course_id}"), None::<&()>).await
}

pub async fn delete_module(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
) -> Result<(), ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/courses/{course_id}/modules/{module_id}"),
        None::<&()>,
    )
    .await
}

pub async fn delete_lesson(
    ctx: &ApiContext,
    course_id: &str,
    module_id: &str,
    lesson_id: &str,
) -> Result<(), ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/courses/{course_id}/modules/{module_id}/lessons/{lesson_id}"),
        None::<&()>,
    )
    .await
}

pub async fn delete_assignment(ctx: &ApiContext, assignment_id: &str) -> Result<(), ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/assignments/{assignment_id}"),
        None::<&()>,
    )
    .await
}

pub async fn unpublish_assignment(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<AssignmentDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/assignments/{assignment_id}/unpublish"),
        Some(&serde_json::json!({})),
    )
    .await
}

// --- Phase 1.5: invitations + redeem ---

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CourseInvitationDto {
    pub id: String,
    pub email: String,
    pub role: String,
    pub status: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CodeSummaryDto {
    pub id: String,
    pub last4: String,
    pub max_uses: Option<i32>,
    pub uses: i32,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct RedeemedDto {
    pub course_id: String,
    pub course_title: String,
}

pub async fn list_course_invitations(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<CourseInvitationDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/invitations"),
        None::<&()>,
    )
    .await
}

pub async fn create_course_invitation(
    ctx: &ApiContext,
    course_id: &str,
    body: &CreateInvitationBody<'_>,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/invitations"),
        Some(body),
    )
    .await
}

pub async fn revoke_course_invitation(
    ctx: &ApiContext,
    course_id: &str,
    invitation_id: &str,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/courses/{course_id}/invitations/{invitation_id}"),
        None::<&()>,
    )
    .await
}

pub async fn list_enrollment_codes(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<CodeSummaryDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/codes"),
        None::<&()>,
    )
    .await
}

pub async fn create_enrollment_code(
    ctx: &ApiContext,
    course_id: &str,
    body: &CreateCodeBody,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/codes"),
        Some(body),
    )
    .await
}

pub async fn revoke_enrollment_code(
    ctx: &ApiContext,
    course_id: &str,
    code_id: &str,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/courses/{course_id}/codes/{code_id}"),
        None::<&()>,
    )
    .await
}

pub async fn accept_invitation(ctx: &ApiContext, token: &str) -> Result<RedeemedDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/invitations/{token}/accept"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn redeem_enrollment_code(ctx: &ApiContext, code: &str) -> Result<RedeemedDto, ApiError> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        code: &'a str,
    }
    fetch_json(ctx, "POST", "/v1/codes/redeem", Some(&Body { code })).await
}

// --- File uploads (begin + complete + get-url) ---

#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct UploadBeginBody<'a> {
    pub filename: &'a str,
    pub content_type: &'a str,
    pub size_bytes: i64,
    pub linked_entity_type: &'a str,
    pub linked_entity_id: String,
    pub purpose: &'a str,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct UploadBeginResponse {
    pub asset_id: String,
    pub presigned_put_url: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct UploadCompleteResponse {
    pub asset_id: String,
    pub status: String,
    pub size_bytes: i64,
    pub content_type: String,
}

pub async fn upload_begin(
    ctx: &ApiContext,
    body: &UploadBeginBody<'_>,
) -> Result<UploadBeginResponse, ApiError> {
    fetch_json(ctx, "POST", "/v1/uploads/begin", Some(body)).await
}

pub async fn upload_complete(
    ctx: &ApiContext,
    asset_id: &str,
) -> Result<UploadCompleteResponse, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/uploads/{asset_id}/complete"),
        Some(&serde_json::json!({})),
    )
    .await
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FileAssetUrlResponse {
    pub url: String,
}

pub async fn file_asset_get_url(
    ctx: &ApiContext,
    asset_id: &str,
) -> Result<FileAssetUrlResponse, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/file-assets/{asset_id}/url"),
        None::<&()>,
    )
    .await
}

pub async fn delete_file_asset(ctx: &ApiContext, asset_id: &str) -> Result<(), ApiError> {
    fetch_json(
        ctx,
        "DELETE",
        &format!("/v1/file-assets/{asset_id}"),
        None::<&()>,
    )
    .await
}

// --- Admin: audit events ---

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AuditEventDto {
    pub id: String,
    pub actor_user_id: String,
    pub actor_email: Option<String>,
    pub actor_display_name: Option<String>,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub metadata: Option<serde_json::Value>,
    pub occurred_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AuditListResponseDto {
    pub events: Vec<AuditEventDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TenantDto {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub status: String,
    pub recording_default: bool,
    pub recording_retention_days: i32,
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct MembershipDto {
    pub user_id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub role: String,
    pub status: String,
    pub joined_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct MembershipListResponseDto {
    pub memberships: Vec<MembershipDto>,
}

pub async fn get_my_tenant(ctx: &ApiContext) -> Result<TenantDto, ApiError> {
    fetch_json(ctx, "GET", "/v1/admin/tenant", None::<&()>).await
}

#[derive(Clone, Debug, serde::Serialize, Default, PartialEq)]
pub struct PatchTenantBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_default: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_retention_days: Option<i32>,
}

pub async fn patch_my_tenant(
    ctx: &ApiContext,
    body: &PatchTenantBody,
) -> Result<TenantDto, ApiError> {
    fetch_json(ctx, "PATCH", "/v1/admin/tenant", Some(body)).await
}

#[derive(Clone, Debug, serde::Serialize, Default, PartialEq)]
pub struct PatchMembershipBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn patch_tenant_membership(
    ctx: &ApiContext,
    user_id: &str,
    body: &PatchMembershipBody,
) -> Result<MembershipDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/admin/tenant/memberships/{user_id}"),
        Some(body),
    )
    .await
}

pub async fn list_tenant_memberships(
    ctx: &ApiContext,
) -> Result<MembershipListResponseDto, ApiError> {
    fetch_json(ctx, "GET", "/v1/admin/tenant/memberships", None::<&()>).await
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FileAssetSummaryDto {
    pub asset_id: String,
    pub owner_user_id: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub linked_entity_type: Option<String>,
    pub linked_entity_id: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FileAssetListResponseDto {
    pub assets: Vec<FileAssetSummaryDto>,
}

pub async fn list_tenant_file_assets(
    ctx: &ApiContext,
) -> Result<FileAssetListResponseDto, ApiError> {
    fetch_json(ctx, "GET", "/v1/admin/file-assets", None::<&()>).await
}

pub async fn list_audit_events(
    ctx: &ApiContext,
    limit: Option<i64>,
    before: Option<&str>,
) -> Result<AuditListResponseDto, ApiError> {
    let mut path = String::from("/v1/admin/audit");
    let mut parts: Vec<String> = Vec::new();
    if let Some(l) = limit {
        parts.push(format!("limit={l}"));
    }
    if let Some(b) = before {
        parts.push(format!("before={}", urlencode(b)));
    }
    if !parts.is_empty() {
        path.push('?');
        path.push_str(&parts.join("&"));
    }
    fetch_json(ctx, "GET", &path, None::<&()>).await
}

fn urlencode(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            other => {
                let mut buf = [0u8; 4];
                let bytes = other.encode_utf8(&mut buf).as_bytes();
                let mut out = String::with_capacity(bytes.len() * 3);
                for b in bytes {
                    out.push_str(&format!("%{:02X}", b));
                }
                out
            }
        })
        .collect()
}

// --- Course recordings list ---

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct CourseRecordingListItemDto {
    pub recording_id: String,
    pub session_id: String,
    pub session_title: String,
    pub starts_at: String,
    pub started_at: String,
    pub ended_at: String,
    pub duration_seconds: i32,
    pub processing_status: String,
    pub has_playback: bool,
}

pub async fn list_course_recordings(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<Vec<CourseRecordingListItemDto>, ApiError> {
    fetch_json(
        ctx,
        "GET",
        &format!("/v1/courses/{course_id}/recordings"),
        None::<&()>,
    )
    .await
}

// --- Live session series (recurring) ---

#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct CreateSeriesBody {
    pub title: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub frequency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byweekday: Option<Vec<String>>,
    pub end_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrence_count: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_until: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_teacher_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_enabled: Option<bool>,
    pub transport_mode: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SeriesDto {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub frequency: String,
    pub end_kind: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct OccurrenceDto {
    pub id: String,
    pub series_id: String,
    pub occurrence_index: i32,
    pub title: String,
    pub status: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub diverged: bool,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SeriesCreatedDto {
    pub series: SeriesDto,
    pub occurrences: Vec<OccurrenceDto>,
}

pub async fn create_series(
    ctx: &ApiContext,
    course_id: &str,
    body: &CreateSeriesBody,
) -> Result<SeriesCreatedDto, ApiError> {
    fetch_json(
        ctx,
        "POST",
        &format!("/v1/courses/{course_id}/sessions"),
        Some(body),
    )
    .await
}

pub async fn delete_series(ctx: &ApiContext, series_id: &str) -> Result<(), ApiError> {
    fetch_json(ctx, "DELETE", &format!("/v1/series/{series_id}"), None::<&()>).await
}

#[derive(Clone, Debug, serde::Serialize, Default, PartialEq)]
pub struct PatchOccurrenceBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn patch_occurrence(
    ctx: &ApiContext,
    session_id: &str,
    body: &PatchOccurrenceBody,
) -> Result<OccurrenceDto, ApiError> {
    fetch_json(
        ctx,
        "PATCH",
        &format!("/v1/sessions/{session_id}"),
        Some(body),
    )
    .await
}

// --- Instant-Start Session: start-now + active-session ---

#[derive(Clone, Debug, serde::Serialize, Default, PartialEq)]
pub struct StartNowBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_enabled: Option<bool>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StartNowResponseDto {
    pub session_id: String,
    pub series_id: String,
    pub title: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub recording_enabled: bool,
    pub transport_mode: String,
    pub status: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StartNowConflictDto {
    pub error: String,
    pub active_session_id: String,
    pub title: String,
    pub starts_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ActiveSessionInfoDto {
    pub session_id: String,
    pub title: String,
    pub starts_at: String,
    pub transport_mode: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ActiveSessionResponseDto {
    pub active: Option<ActiveSessionInfoDto>,
}

/// Result type for start-now: distinguishes 409-conflict (carries the
/// active session info) from other API errors.
pub enum StartNowOutcome {
    Created(StartNowResponseDto),
    Conflict(StartNowConflictDto),
    Failed(ApiError),
}

pub async fn start_session_now(
    ctx: &ApiContext,
    course_id: &str,
    body: &StartNowBody,
) -> StartNowOutcome {
    let path = format!("/v1/courses/{course_id}/sessions/start-now");
    match fetch_json::<StartNowResponseDto>(ctx, "POST", &path, Some(body)).await {
        Ok(dto) => StartNowOutcome::Created(dto),
        Err(ApiError::Status(409, body_str)) => {
            match serde_json::from_str::<StartNowConflictDto>(&body_str) {
                Ok(conflict) => StartNowOutcome::Conflict(conflict),
                Err(_) => StartNowOutcome::Failed(ApiError::Status(409, body_str)),
            }
        }
        Err(e) => StartNowOutcome::Failed(e),
    }
}

pub async fn get_active_session(
    ctx: &ApiContext,
    course_id: &str,
) -> Result<ActiveSessionResponseDto, ApiError> {
    let path = format!("/v1/courses/{course_id}/active-session");
    fetch_json(ctx, "GET", &path, None::<&()>).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_course_body_preserves_cover_asset_double_option_semantics() {
        let omitted = PatchCourseBody {
            title: None,
            description: None,
            status: None,
            cover_asset_id: None,
        };
        assert_eq!(
            serde_json::to_value(&omitted).unwrap(),
            serde_json::json!({})
        );

        let cleared = PatchCourseBody {
            title: None,
            description: None,
            status: None,
            cover_asset_id: Some(None),
        };
        assert_eq!(
            serde_json::to_value(&cleared).unwrap(),
            serde_json::json!({ "cover_asset_id": null })
        );
    }

    #[test]
    fn patch_module_body_omits_unset_fields() {
        let omitted = PatchModuleBody { title: None };
        assert_eq!(
            serde_json::to_value(&omitted).unwrap(),
            serde_json::json!({})
        );

        let with_title = PatchModuleBody {
            title: Some("Renamed module"),
        };
        assert_eq!(
            serde_json::to_value(&with_title).unwrap(),
            serde_json::json!({ "title": "Renamed module" })
        );
    }

    #[test]
    fn patch_lesson_body_omits_unset_fields() {
        let omitted = PatchLessonBody::default();
        assert_eq!(
            serde_json::to_value(&omitted).unwrap(),
            serde_json::json!({})
        );

        let with_title = PatchLessonBody {
            title: Some("Renamed lesson"),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&with_title).unwrap(),
            serde_json::json!({ "title": "Renamed lesson" })
        );

        // body_md and live_session_id round-trip when set.
        let with_body = PatchLessonBody {
            body_md: Some("# Hi"),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&with_body).unwrap(),
            serde_json::json!({ "body_md": "# Hi" })
        );

        let with_session = PatchLessonBody {
            live_session_id: Some(Some("abc")),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&with_session).unwrap(),
            serde_json::json!({ "live_session_id": "abc" })
        );
    }
}
