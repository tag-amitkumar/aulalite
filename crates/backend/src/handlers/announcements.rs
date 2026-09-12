// crates/backend/src/handlers/announcements.rs
//! Course announcements: staff post; everyone who can read the course reads.
//!
//! Routes (all under the authed router, course-scoped):
//!   * GET    /v1/courses/{cid}/announcements        — list newest-first, read-gated
//!   * POST   /v1/courses/{cid}/announcements        — staff-only; title + body_md
//!   * DELETE /v1/courses/{cid}/announcements/{id}     — author or course staff
//!
//! On POST we fan a "course_announcement" notification out to every enrolled
//! student via the `services::notifications::notify` facade — mirroring the
//! grade-release path in `handlers::submissions::notify_grade_released` — and
//! emit the `announcement.created` outbound webhook. The notify title/body are
//! plain text the facade HTML-escapes on the email path; the body we pass is a
//! short escaped-safe summary, not the raw markdown.
//!
//! Both of those are BACKGROUND work: the announcement row is already committed
//! when they run, they must never fail the POST, and they must never hold the
//! request open (a 300-student course would otherwise serialise 300 provider
//! round trips inside it). `create` therefore hands an owned
//! `AnnouncementFanout` to `tokio::spawn` and returns immediately.
use std::sync::Arc;

use axum::extract::{Extension, Path, State};
use axum::{routing, Json, Router};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

const MAX_TITLE_LEN: usize = 200;
const MAX_BODY_LEN: usize = 10_000;
/// How many per-student `notify` calls the background fan-out runs at once.
/// Bounded so a large course does not burst hundreds of concurrent provider
/// requests (and pool connections) at Resend/FCM.
const NOTIFY_CONCURRENCY: usize = 8;

#[derive(Deserialize)]
pub struct CreateAnnouncement {
    pub title: String,
    pub body_md: String,
}

#[derive(Serialize)]
pub struct AnnouncementDto {
    pub id: Uuid,
    pub course_id: Uuid,
    pub author_user_id: Uuid,
    pub author_display_name: Option<String>,
    pub author_email: Option<String>,
    pub title: String,
    pub body_md: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<db::announcements::AnnouncementRow> for AnnouncementDto {
    fn from(r: db::announcements::AnnouncementRow) -> Self {
        Self {
            id: r.id,
            course_id: r.course_id,
            author_user_id: r.author_user_id,
            author_display_name: r.author_display_name,
            author_email: r.author_email,
            title: r.title,
            body_md: r.body_md,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/courses/{cid}/announcements",
            routing::get(list).post(create),
        )
        .route(
            "/v1/courses/{cid}/announcements/{id}",
            routing::delete(delete_one),
        )
}

fn is_org_admin(ctx: &RequestContext) -> bool {
    ctx.can_manage_organization()
}

/// Course-scoped staff gate (course owner / active teacher-ta member / org_admin
/// / platform_admin). `platform_admin` always passes.
async fn require_course_staff(
    state: &AppState,
    ctx: &RequestContext,
    course_id: Uuid,
) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        return Ok(());
    }
    if !db::courses::caller_can_staff_course(
        &state.pool,
        course_id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// Read gate: anyone who can read the course (owner / any active member /
/// org_admin / platform_admin).
async fn require_course_read(
    state: &AppState,
    ctx: &RequestContext,
    course_id: Uuid,
) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        return Ok(());
    }
    if !db::courses::caller_can_read_course(
        &state.pool,
        course_id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
) -> Result<Json<Vec<AnnouncementDto>>, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    require_course_read(&s, &ctx, cid).await?;
    let rows = db::announcements::list_for_course(&s.pool, tenant, cid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(AnnouncementDto::from).collect()))
}

async fn create(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(cid): Path<Uuid>,
    Json(body): Json<CreateAnnouncement>,
) -> Result<Json<AnnouncementDto>, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    require_course_staff(&s, &ctx, cid).await?;

    let title = body.title.trim();
    let body_md = body.body_md.trim();
    if title.is_empty() {
        return Err(ApiError::Validation("title_required".into()));
    }
    // Validate by char count (not byte length) so multibyte titles aren't
    // rejected early. Limits: title <= 200 chars, body_md <= 10000 chars.
    if title.chars().count() > MAX_TITLE_LEN {
        return Err(ApiError::Validation("title_too_long".into()));
    }
    if body_md.is_empty() {
        return Err(ApiError::Validation("body_required".into()));
    }
    if body_md.chars().count() > MAX_BODY_LEN {
        return Err(ApiError::Validation("body_too_long".into()));
    }

    // Defense-in-depth: sanitize the stored title/body (strip control chars,
    // raw HTML, and dangerous URL schemes) before persistence.
    let title = crate::services::sanitize::clean_text(title, MAX_TITLE_LEN);
    let body_md = crate::services::sanitize::clean_markdown(body_md, MAX_BODY_LEN);
    let row = db::announcements::insert(&s.pool, tenant, cid, ctx.user_id, &title, &body_md)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let dto = AnnouncementDto::from(row);
    // Best-effort student fan-out + outbound webhook. The announcement is
    // already committed; neither may fail the POST, and neither runs on the
    // request path (see the module header).
    AnnouncementFanout::from_state(&s, tenant, cid, &dto).spawn();
    Ok(Json(dto))
}

async fn delete_one(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((cid, id)): Path<(Uuid, Uuid)>,
) -> Result<axum::http::StatusCode, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    // The row must exist (and be in this course/tenant) to authorize.
    let row = db::announcements::fetch_in_course(&s.pool, tenant, cid, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::NotFound)?;
    // Author may always delete their own; otherwise require course staff.
    if row.author_user_id != ctx.user_id {
        require_course_staff(&s, &ctx, cid).await?;
    }
    let deleted = db::announcements::delete_in_course(&s.pool, tenant, cid, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !deleted {
        return Err(ApiError::NotFound);
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// Everything the post-create background work needs, OWNED. Handles are cloned
/// out of `AppState` (all of them are `PgPool`/`Arc<dyn …>`/`String`) so the
/// spawned task borrows nothing from the request.
struct AnnouncementFanout {
    pool: sqlx::PgPool,
    email: Arc<dyn crate::services::notifications::EmailNotifier>,
    push: Arc<dyn crate::services::notifications::PushSender>,
    tenant_id: Uuid,
    course_id: Uuid,
    announcement_id: Uuid,
    author_user_id: Uuid,
    /// The announcement title as stored (webhook payload).
    title: String,
    /// The same title wrapped for the notification headline.
    notify_title: String,
    /// A short plain-text preview of the body for the notification body. The
    /// notify facade HTML-escapes this on the email path; we pass a collapsed,
    /// truncated plain-text summary (not the raw markdown) so the in-app/email
    /// body stays a single tidy line.
    preview: String,
    link: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

impl AnnouncementFanout {
    fn from_state(
        state: &AppState,
        tenant_id: Uuid,
        course_id: Uuid,
        dto: &AnnouncementDto,
    ) -> Self {
        Self {
            pool: state.pool.clone(),
            email: state.email_notifier.clone(),
            push: state.push_sender.clone(),
            tenant_id,
            course_id,
            announcement_id: dto.id,
            author_user_id: dto.author_user_id,
            title: dto.title.clone(),
            notify_title: format!("New announcement: {}", dto.title),
            preview: body_preview(&dto.body_md),
            link: format!(
                "{}/courses/{}/announcements",
                state.app_origin.trim_end_matches('/'),
                course_id
            ),
            created_at: dto.created_at,
        }
    }

    /// Run the background work detached from the request. NEVER propagates an
    /// error: every failure is logged and dropped.
    fn spawn(self) {
        tokio::spawn(async move {
            self.emit_webhook().await;
            self.notify_enrolled_students().await;
        });
    }

    /// Enqueue the `announcement.created` outbound webhook for every active
    /// subscription in the tenant. `emit_event` opens its own tenant-GUC
    /// transaction, so this runs AFTER the insert has committed.
    async fn emit_webhook(&self) {
        let payload = serde_json::json!({
            "announcement_id": self.announcement_id,
            "course_id": self.course_id,
            "author_user_id": self.author_user_id,
            "title": self.title,
            "created_at": self.created_at,
        });
        if let Err(e) = crate::services::webhook_delivery::emit_event(
            &self.pool,
            self.tenant_id,
            "announcement.created",
            payload,
        )
        .await
        {
            tracing::warn!(error = %e, course_id = %self.course_id, "announcement webhook enqueue failed");
        }
    }

    /// Best-effort "new announcement" notification to every enrolled student,
    /// via the notify facade (in-app + email + push, honoring each user's
    /// preferences), at most `NOTIFY_CONCURRENCY` at a time.
    async fn notify_enrolled_students(&self) {
        let student_ids = match db::announcements::list_enrolled_student_ids(
            &self.pool,
            self.tenant_id,
            self.course_id,
        )
        .await
        {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!(?e, course_id = %self.course_id, "notify_enrolled_students: student lookup failed");
                return;
            }
        };
        if student_ids.is_empty() {
            return;
        }
        stream::iter(student_ids)
            .for_each_concurrent(NOTIFY_CONCURRENCY, |student_id| async move {
                crate::services::notifications::notify(
                    &self.pool,
                    self.email.as_ref(),
                    self.push.as_ref(),
                    self.tenant_id,
                    student_id,
                    "course_announcement",
                    &self.notify_title,
                    Some(&self.preview),
                    Some(&self.link),
                )
                .await;
            })
            .await;
    }
}

/// Collapse markdown whitespace to a single line and truncate to ~140 chars for
/// a notification preview. Pure so it's unit-testable.
fn body_preview(body_md: &str) -> String {
    let collapsed: String = body_md.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 140 {
        let head: String = collapsed.chars().take(137).collect();
        format!("{head}…")
    } else {
        collapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_preview_collapses_and_truncates() {
        assert_eq!(body_preview("hello   world\n\nfoo"), "hello world foo");
        let long = "x ".repeat(200);
        let p = body_preview(&long);
        assert!(p.chars().count() <= 140, "preview too long: {}", p.len());
        assert!(p.ends_with('…'), "expected ellipsis: {p}");
    }

    #[test]
    fn body_preview_empty_stays_empty() {
        assert_eq!(body_preview("   \n  "), "");
    }
}
