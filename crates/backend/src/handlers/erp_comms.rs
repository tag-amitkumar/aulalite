// crates/backend/src/handlers/erp_comms.rs
//! Phase 6 ERP expansion: comms + governance — circulars (org-wide notices with
//! read receipts), PTM (parent-teacher meeting slots + capacity-guarded
//! bookings), grievances (ticketed complaints with comments + status workflow),
//! document vault (student/staff KYC records), and compliance reports.
//!
//! Auth shape mirrors `handlers::erp_foundation`: every handler extracts
//! `Extension<RequestContext>` (built by the auth middleware) and scopes all
//! reads/writes to `ctx.tenant_id` inside a `db::begin_with_context` tx, so
//! the FORCE RLS `tenant_isolation` policies apply under `aulalite_app`.
//! Capability gates (via `core_types` through `RequestContext`):
//!   * circulars write/publish/archive  — OrganizationManage / MembersManage / Teach
//!   * circulars read                   — any tenant member, audience-scoped
//!     (staff see everything; students see all+students+batch/program/campus;
//!     parents see all+parents+batch/program/campus)
//!   * PTM slots manage                 — OrganizationManage / Teach
//!   * PTM book                         — any tenant member (capacity-guarded)
//!   * grievances raise                 — any tenant member
//!   * grievances staff actions         — OrganizationManage / MembersManage /
//!     Teach / Assist (assign, status, internal notes, list-all)
//!   * vault register                   — any tenant member (own docs)
//!   * vault read (list/get)            — OrganizationManage / MembersManage
//!     (everyone else sees only their own docs / own staff-profile docs)
//!   * vault verify                     — OrganizationManage / MembersManage
//!   * compliance generate              — OrganizationManage
//!   * compliance list                  — OrganizationManage / MembersManage
//!
//! Wiring (NOT done here — `handlers::mod` / `lib.rs` are untouched):
//! ```ignore
//! .merge(handlers::erp_comms::routes())
//! ```
//!
//! NOTE: there is no `crate::auth::middleware::AuthContext` type — the actual
//! extractor pattern is `Extension<RequestContext>`; this file follows that.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::sanitize::{clean_markdown, clean_text};
use crate::AppState;

// ---------------------------------------------------------------------------
// Pagination + shared helpers
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct Pagination {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

fn page(q: &Pagination) -> (i64, i64) {
    (
        q.limit.unwrap_or(50).clamp(1, 100),
        q.offset.unwrap_or(0).max(0),
    )
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

/// Map Postgres integrity errors to stable API errors: unique violations become
/// 409 `already_exists`, foreign-key violations become 422
/// `reference_not_found` (or `still_referenced` on DELETE). Mirrors
/// `handlers::erp_foundation`.
fn integrity_err(e: sqlx::Error, on_delete: bool) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict("already_exists".into()),
            Some("23503") if on_delete => {
                return ApiError::Conflict("still_referenced".into());
            }
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Circulars write / publish / archive.
fn require_circular_write(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Any staff visibility (grievance staff actions, vault/compliance reads, ...).
fn require_staff(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization()
        || ctx.can_manage_members()
        || ctx.can_teach()
        || ctx.can_assist()
    {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// PTM slot management.
fn require_ptm_manage(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Vault verification (front-office staff checking KYC).
fn require_vault_verify(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Vault reads expose KYC PII (including `storage_key`), so they follow the
/// verification gate rather than the broad staff gate: Teach/Assist fall
/// through to the owner / own-staff-profile branches.
fn is_vault_reader(ctx: &RequestContext) -> bool {
    require_vault_verify(ctx).is_ok()
}

fn is_staff(ctx: &RequestContext) -> bool {
    require_staff(ctx).is_ok()
}

fn is_circular_writer(ctx: &RequestContext) -> bool {
    require_circular_write(ctx).is_ok()
}

fn req_title(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(clean_text(trimmed, max_chars))
}

fn req_enum(value: &str, field: &str, allowed: &[&str]) -> Result<String, ApiError> {
    let v = value.trim();
    if allowed.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!(
            "invalid {field} '{v}' (expected one of {})",
            allowed.join("/")
        )))
    }
}

fn opt_enum(
    value: Option<String>,
    field: &str,
    allowed: &[&str],
) -> Result<Option<String>, ApiError> {
    value.map(|v| req_enum(&v, field, allowed)).transpose()
}

/// Collapse whitespace to a single line and truncate to ~140 chars for a
/// notification preview. Pure so it's unit-testable (mirrors announcements).
fn body_preview(body: &str) -> String {
    let collapsed: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 140 {
        let head: String = collapsed.chars().take(137).collect();
        format!("{head}…")
    } else {
        collapsed
    }
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        // Circulars
        .route(
            "/v1/circulars",
            routing::post(create_circular).get(list_circulars),
        )
        .route(
            "/v1/circulars/unread-count",
            routing::get(circular_unread_count),
        )
        .route(
            "/v1/circulars/{id}",
            routing::get(get_circular)
                .patch(patch_circular)
                .delete(delete_circular),
        )
        .route(
            "/v1/circulars/{id}/publish",
            routing::post(publish_circular),
        )
        .route(
            "/v1/circulars/{id}/archive",
            routing::post(archive_circular),
        )
        .route("/v1/circulars/{id}/read", routing::post(mark_circular_read))
        // PTM
        .route("/v1/ptm-slots", routing::post(create_slot).get(list_slots))
        .route(
            "/v1/ptm-slots/{id}",
            routing::get(get_slot).patch(patch_slot),
        )
        .route("/v1/ptm-slots/{id}/book", routing::post(book_slot))
        .route("/v1/ptm-bookings", routing::get(list_bookings))
        .route("/v1/ptm-bookings/{id}", routing::patch(update_booking))
        // Grievances
        .route(
            "/v1/grievances",
            routing::post(raise_grievance).get(list_grievances),
        )
        .route(
            "/v1/grievances/{id}",
            routing::get(get_grievance).patch(patch_grievance),
        )
        .route(
            "/v1/grievances/{id}/comments",
            routing::get(list_grievance_comments).post(add_grievance_comment),
        )
        .route(
            "/v1/grievances/{id}/status",
            routing::post(set_grievance_status),
        )
        // Vault
        .route("/v1/vault", routing::post(register_doc).get(list_docs))
        .route("/v1/vault/{id}", routing::get(get_doc).delete(delete_doc))
        .route("/v1/vault/{id}/verify", routing::patch(verify_doc))
        // Compliance
        .route(
            "/v1/compliance-reports",
            routing::post(generate_report).get(list_reports),
        )
        .route("/v1/compliance-reports/{id}", routing::get(get_report))
}

// ===========================================================================
// Circulars
// ===========================================================================

const CIRCULAR_AUDIENCES: &[&str] = &[
    "all", "staff", "students", "parents", "batch", "program", "campus",
];
const CIRCULAR_STATUSES: &[&str] = &["draft", "published", "archived"];
const CIRCULAR_PRIORITIES: &[&str] = &["normal", "urgent"];
const MAX_CIRCULAR_TITLE: usize = 300;
const MAX_CIRCULAR_BODY: usize = 20_000;

/// UUID-shape guard (inlined in the SQL below) before casting
/// `audience_filter` text to uuid. Malformed filter values fail closed (row
/// hidden) instead of erroring.
fn is_learner(ctx: &RequestContext) -> bool {
    ctx.has_capability(core_types::Capability::Learn)
}

fn is_parent_caller(ctx: &RequestContext) -> bool {
    ctx.has_capability(core_types::Capability::ParentRead)
}

/// Parse a targeted audience id from `audience_filter` (`batch_id` /
/// `program_id` / `campus_id`). Returns `None` when the key is missing/empty
/// (backward compat: legacy targeted rows with no filter stay visible to the
/// whole role) or malformed. Callers treat `None` as "no filter => visible".
fn circular_filter_uuid(filter: &Value, key: &str) -> Option<Uuid> {
    filter
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| Uuid::parse_str(v).ok())
}

/// Does the student `user_id` belong to the cohort targeted by `c`?
/// `all`/`students` are role-wide (true); `staff`/`parents` are never visible
/// to students; `batch`/`program`/`campus` resolve against the caller's active
/// `batch_enrollments` plus their `student_profiles` row (profile `batch_id`
/// covers SIS-assigned cohorts that have no enrollment row yet). A missing
/// filter key keeps backward compat (visible to the whole role).
async fn student_matches_circular(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
    c: &CircularDto,
) -> Result<bool, ApiError> {
    match c.audience.as_str() {
        "all" | "students" => Ok(true),
        "staff" | "parents" => Ok(false),
        "batch" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "batch_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM batch_enrollments be
                     WHERE be.tenant_id = $1 AND be.user_id = $2
                       AND be.status = 'active' AND be.batch_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM student_profiles sp
                     WHERE sp.tenant_id = $1 AND sp.user_id = $2
                       AND sp.batch_id = $3
                 )",
            )
            .bind(tenant)
            .bind(user_id)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        "program" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "program_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM student_profiles sp
                     WHERE sp.tenant_id = $1 AND sp.user_id = $2
                       AND sp.program_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM batch_enrollments be
                    JOIN batches b ON b.id = be.batch_id
                     WHERE be.tenant_id = $1 AND be.user_id = $2
                       AND be.status = 'active' AND b.program_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM student_profiles sp
                    JOIN batches b ON b.id = sp.batch_id
                     WHERE sp.tenant_id = $1 AND sp.user_id = $2
                       AND b.program_id = $3
                 )",
            )
            .bind(tenant)
            .bind(user_id)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        "campus" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "campus_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM batch_enrollments be
                    JOIN batches b ON b.id = be.batch_id
                     WHERE be.tenant_id = $1 AND be.user_id = $2
                       AND be.status = 'active' AND b.campus_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM student_profiles sp
                    JOIN batches b ON b.id = sp.batch_id
                     WHERE sp.tenant_id = $1 AND sp.user_id = $2
                       AND b.campus_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM student_profiles sp
                    JOIN programs p ON p.id = sp.program_id
                     WHERE sp.tenant_id = $1 AND sp.user_id = $2
                       AND p.campus_id = $3
                 )",
            )
            .bind(tenant)
            .bind(user_id)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        _ => Ok(false),
    }
}

/// Does any child linked to parent `user_id` belong to the cohort targeted by
/// `c`? Links come from `parent_links`; the child's cohort resolves the same
/// way as the student path (active enrollments + SIS profile). Missing filter
/// key keeps backward compat (visible to the whole parent role).
async fn parent_matches_circular(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    parent_user_id: Uuid,
    c: &CircularDto,
) -> Result<bool, ApiError> {
    match c.audience.as_str() {
        "all" | "parents" => Ok(true),
        "staff" | "students" => Ok(false),
        "batch" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "batch_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN batch_enrollments be
                      ON be.user_id = pl.student_user_id
                     AND be.tenant_id = pl.tenant_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND be.status = 'active' AND be.batch_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN student_profiles sp
                      ON sp.user_id = pl.student_user_id
                     AND sp.tenant_id = pl.tenant_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND sp.batch_id = $3
                 )",
            )
            .bind(parent_user_id)
            .bind(tenant)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        "program" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "program_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN student_profiles sp
                      ON sp.user_id = pl.student_user_id
                     AND sp.tenant_id = pl.tenant_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND sp.program_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN batch_enrollments be
                      ON be.user_id = pl.student_user_id
                     AND be.tenant_id = pl.tenant_id
                    JOIN batches b ON b.id = be.batch_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND be.status = 'active' AND b.program_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN student_profiles sp
                      ON sp.user_id = pl.student_user_id
                     AND sp.tenant_id = pl.tenant_id
                    JOIN batches b ON b.id = sp.batch_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND b.program_id = $3
                 )",
            )
            .bind(parent_user_id)
            .bind(tenant)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        "campus" => {
            let Some(target) = circular_filter_uuid(&c.audience_filter, "campus_id") else {
                return Ok(true);
            };
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN batch_enrollments be
                      ON be.user_id = pl.student_user_id
                     AND be.tenant_id = pl.tenant_id
                    JOIN batches b ON b.id = be.batch_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND be.status = 'active' AND b.campus_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN student_profiles sp
                      ON sp.user_id = pl.student_user_id
                     AND sp.tenant_id = pl.tenant_id
                    JOIN batches b ON b.id = sp.batch_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND b.campus_id = $3
                 ) OR EXISTS (
                    SELECT 1 FROM parent_links pl
                    JOIN student_profiles sp
                      ON sp.user_id = pl.student_user_id
                     AND sp.tenant_id = pl.tenant_id
                    JOIN programs p ON p.id = sp.program_id
                     WHERE pl.parent_user_id = $1 AND pl.tenant_id = $2
                       AND p.campus_id = $3
                 )",
            )
            .bind(parent_user_id)
            .bind(tenant)
            .bind(target)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
            Ok(hit)
        }
        _ => Ok(false),
    }
}

/// Full per-caller visibility for a single circular row (used by get/read).
/// Writers see everything (drafts included); everyone else sees published rows
/// whose audience covers their role AND whose targeted filter matches their
/// cohort (students via enrollments/profile, parents via linked children).
async fn is_circular_visible_to_caller(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    ctx: &RequestContext,
    c: &CircularDto,
) -> Result<bool, ApiError> {
    if is_circular_writer(ctx) {
        return Ok(true);
    }
    if c.status != "published" {
        return Ok(false);
    }
    // Staff non-writers + graders see every published notice (matches the
    // audience-wide branch in `visible_audiences`).
    if is_staff(ctx) || ctx.has_capability(core_types::Capability::Grade) {
        return Ok(true);
    }
    let learner = is_learner(ctx);
    let parent = is_parent_caller(ctx);
    match c.audience.as_str() {
        "all" => Ok(true),
        "staff" => Ok(false),
        "students" => Ok(learner),
        "parents" => Ok(parent),
        "batch" | "program" | "campus" => {
            if learner && student_matches_circular(tx, tenant, ctx.user_id, c).await? {
                return Ok(true);
            }
            if parent && parent_matches_circular(tx, tenant, ctx.user_id, c).await? {
                return Ok(true);
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// Audiences visible to this caller. Staff (teach/assist/grade/manage) see
/// everything; learners see `all`/`students` plus the batch/program/campus
/// notices whose `audience_filter` matches their enrollments/profile; parents
/// see `all`/`parents` plus targeted notices matching a linked child.
/// Targeted rows with no filter key stay visible to the whole role (backward
/// compat for rows written before the filter requirement).
fn visible_audiences(ctx: &RequestContext) -> Vec<String> {
    if is_staff(ctx) || ctx.has_capability(core_types::Capability::Grade) || is_circular_writer(ctx)
    {
        return CIRCULAR_AUDIENCES.iter().map(|s| s.to_string()).collect();
    }
    if ctx.has_capability(core_types::Capability::Learn) {
        return ["all", "students", "batch", "program", "campus"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
    if ctx.has_capability(core_types::Capability::ParentRead) {
        return ["all", "parents", "batch", "program", "campus"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
    vec!["all".to_string()]
}

/// Hard ceiling on a single publish fan-out. A tenant larger than this simply
/// does not get individually notified past the cap; the notice is still
/// visible to everyone through the normal list/unread paths.
const MAX_NOTIFY_RECIPIENTS: i64 = 5_000;

/// Membership-side cohort predicates for the publish fan-out. `tm` is the
/// `tenant_memberships` row under test and `$2` is the resolved target id
/// (`batch_id` / `program_id` / `campus_id`). These mirror
/// `STUDENT_TARGET_SQL` / `PARENT_TARGET_SQL` so a notification never reaches
/// someone who would be 403'd on the circular itself.
const NOTIFY_BATCH_SQL: &str = "\
  (tm.role = 'student' AND ( \
    EXISTS (SELECT 1 FROM batch_enrollments be WHERE be.tenant_id = tm.tenant_id AND be.user_id = tm.user_id AND be.status = 'active' AND be.batch_id = $2) \
    OR EXISTS (SELECT 1 FROM student_profiles sp WHERE sp.tenant_id = tm.tenant_id AND sp.user_id = tm.user_id AND sp.batch_id = $2) \
  )) \
  OR (tm.role = 'parent' AND ( \
    EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND be.status = 'active' AND be.batch_id = $2) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND sp.batch_id = $2) \
  ))";

const NOTIFY_PROGRAM_SQL: &str = "\
  (tm.role = 'student' AND ( \
    EXISTS (SELECT 1 FROM student_profiles sp WHERE sp.tenant_id = tm.tenant_id AND sp.user_id = tm.user_id AND sp.program_id = $2) \
    OR EXISTS (SELECT 1 FROM batch_enrollments be JOIN batches b ON b.id = be.batch_id WHERE be.tenant_id = tm.tenant_id AND be.user_id = tm.user_id AND be.status = 'active' AND b.program_id = $2) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN batches b ON b.id = sp.batch_id WHERE sp.tenant_id = tm.tenant_id AND sp.user_id = tm.user_id AND b.program_id = $2) \
  )) \
  OR (tm.role = 'parent' AND ( \
    EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND sp.program_id = $2) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id JOIN batches b ON b.id = be.batch_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND be.status = 'active' AND b.program_id = $2) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN batches b ON b.id = sp.batch_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND b.program_id = $2) \
  ))";

const NOTIFY_CAMPUS_SQL: &str = "\
  (tm.role = 'student' AND ( \
    EXISTS (SELECT 1 FROM batch_enrollments be JOIN batches b ON b.id = be.batch_id WHERE be.tenant_id = tm.tenant_id AND be.user_id = tm.user_id AND be.status = 'active' AND b.campus_id = $2) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN batches b ON b.id = sp.batch_id WHERE sp.tenant_id = tm.tenant_id AND sp.user_id = tm.user_id AND b.campus_id = $2) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN programs p ON p.id = sp.program_id WHERE sp.tenant_id = tm.tenant_id AND sp.user_id = tm.user_id AND p.campus_id = $2) \
  )) \
  OR (tm.role = 'parent' AND ( \
    EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id JOIN batches b ON b.id = be.batch_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND be.status = 'active' AND b.campus_id = $2) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN batches b ON b.id = sp.batch_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND b.campus_id = $2) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN programs p ON p.id = sp.program_id WHERE pl.parent_user_id = tm.user_id AND pl.tenant_id = tm.tenant_id AND p.campus_id = $2) \
  ))";

/// Membership predicate for a targeted publish fan-out. `None` means "no
/// cohort predicate applies" — either the audience is role-wide, or it is a
/// legacy targeted row with no usable filter key, which every read path also
/// treats as visible to the whole role.
fn notify_cohort_sql(audience: &str, filter: &Value) -> Option<(&'static str, Uuid)> {
    let (sql, key): (&'static str, &str) = match audience {
        "batch" => (NOTIFY_BATCH_SQL, "batch_id"),
        "program" => (NOTIFY_PROGRAM_SQL, "program_id"),
        "campus" => (NOTIFY_CAMPUS_SQL, "campus_id"),
        _ => return None,
    };
    circular_filter_uuid(filter, key).map(|target| (sql, target))
}

/// Is `audience` targeted with a filter key the read paths cannot resolve? The
/// UUID-shape guard in `STUDENT_TARGET_SQL` / `PARENT_TARGET_SQL` turns a
/// non-UUID id into NULL, so such a circular is visible to NOBODY — and its
/// publish must therefore notify nobody either. An absent/empty key is a
/// different case: that stays visible (and notifiable) to the whole role.
fn circular_target_unresolvable(audience: &str, filter: &Value) -> bool {
    let key = match audience {
        "batch" => "batch_id",
        "program" => "program_id",
        "campus" => "campus_id",
        _ => return false,
    };
    let raw = filter.get(key).and_then(Value::as_str);
    let present = raw.is_some_and(|v| !v.trim().is_empty());
    present && circular_filter_uuid(filter, key).is_none()
}

/// Tenant_membership roles to fan a publish notification out to per audience.
fn audience_roles(audience: &str) -> Vec<String> {
    let roles: &[&str] = match audience {
        "staff" => &["org_admin", "teacher", "ta"],
        "students" => &["student"],
        "parents" => &["parent"],
        "batch" | "program" | "campus" => &["student", "parent"],
        _ => &["org_admin", "teacher", "ta", "student", "parent"],
    };
    roles.iter().map(|s| s.to_string()).collect()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CircularDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub title: String,
    pub body_html: String,
    pub audience: String,
    pub audience_filter: Value,
    pub published_by: Uuid,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub status: String,
    pub priority: String,
    pub is_read: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const CIRCULAR_COLS: &str = "c.id, c.tenant_id, c.title, c.body_html, c.audience,
    c.audience_filter, c.published_by, c.published_at, c.status, c.priority,
    EXISTS(SELECT 1 FROM circular_reads r
            WHERE r.circular_id = c.id AND r.user_id = $3) AS is_read,
    c.created_at, c.updated_at";

#[derive(Deserialize)]
pub struct CreateCircular {
    pub title: String,
    pub body_html: String,
    #[serde(default = "default_audience")]
    pub audience: String,
    #[serde(default = "default_filter")]
    pub audience_filter: Value,
    #[serde(default = "default_priority")]
    pub priority: String,
}

fn default_audience() -> String {
    "all".to_string()
}

fn default_filter() -> Value {
    Value::Object(Default::default())
}

fn default_priority() -> String {
    "normal".to_string()
}

#[derive(Deserialize, Default)]
pub struct PatchCircular {
    pub title: Option<String>,
    pub body_html: Option<String>,
    pub audience: Option<String>,
    #[serde(default)]
    pub audience_filter: Option<Value>,
    pub priority: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ListCircularsQuery {
    #[serde(flatten)]
    pub page: Pagination,
    /// Staff-only filter; learners/parents always see published-visible.
    pub status: Option<String>,
}

fn req_audience_filter(audience: &str, filter: &Value) -> Result<Value, ApiError> {
    if !filter.is_object() {
        return Err(ApiError::Validation(
            "audience_filter_must_be_object".into(),
        ));
    }
    // Targeted audiences must name their target so the notice is routable.
    let key = match audience {
        "batch" => Some("batch_id"),
        "program" => Some("program_id"),
        "campus" => Some("campus_id"),
        _ => None,
    };
    if let Some(key) = key {
        let ok = filter
            .get(key)
            .and_then(Value::as_str)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if !ok {
            return Err(ApiError::Validation(format!(
                "audience_filter_{key}_required"
            )));
        }
    }
    Ok(filter.clone())
}

async fn create_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateCircular>,
) -> Result<Json<CircularDto>, ApiError> {
    require_circular_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let title = req_title(&body.title, "title", MAX_CIRCULAR_TITLE)?;
    if body.body_html.trim().is_empty() {
        return Err(ApiError::Validation("body_required".into()));
    }
    if body.body_html.chars().count() > MAX_CIRCULAR_BODY {
        return Err(ApiError::Validation("body_too_long".into()));
    }
    let audience = req_enum(&body.audience, "audience", CIRCULAR_AUDIENCES)?;
    let audience_filter = req_audience_filter(&audience, &body.audience_filter)?;
    let priority = req_enum(&body.priority, "priority", CIRCULAR_PRIORITIES)?;
    // Defense-in-depth: strip executable HTML before persistence so the stored
    // value is safe on every render path (mirrors announcements/discussions).
    // NOTE: clean_markdown strips raw HTML tags and keeps the visible text.
    let body_html = clean_markdown(body.body_html.trim(), MAX_CIRCULAR_BODY);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
        "WITH ins AS (
            INSERT INTO circulars
                (tenant_id, title, body_html, audience, audience_filter,
                 published_by, status, priority)
            VALUES ($1, $2, $4, $5, $6, $7, 'draft', $8)
            RETURNING id, tenant_id, title, body_html, audience, audience_filter,
                      published_by, published_at, status, priority,
                      created_at, updated_at
        )
        SELECT {CIRCULAR_COLS} FROM ins c"
    )))
    .bind(tenant)
    .bind(&title)
    .bind(ctx.user_id)
    .bind(&body_html)
    .bind(&audience)
    .bind(&audience_filter)
    .bind(ctx.user_id)
    .bind(&priority)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

/// Shared targeted-visibility predicates for the list/unread-count SQL.
/// `$2` is always the caller (`$1` the tenant, `$3` the `is_read` caller in
/// list queries). `NULLIF(filter,'') IS NULL` keeps backward compat: legacy
/// targeted rows with no filter key stay visible to the whole role.
/// Malformed ids fail closed via the UUID-shape guard before the cast.
const STUDENT_TARGET_SQL: &str = "\
  c.audience IN ('all','students') \
  OR (c.audience = 'batch' AND ( \
    NULLIF(c.audience_filter->>'batch_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM batch_enrollments be WHERE be.tenant_id = c.tenant_id AND be.user_id = $2 AND be.status = 'active' AND be.batch_id = CASE WHEN c.audience_filter->>'batch_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'batch_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM student_profiles sp WHERE sp.tenant_id = c.tenant_id AND sp.user_id = $2 AND sp.batch_id = CASE WHEN c.audience_filter->>'batch_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'batch_id')::uuid ELSE NULL END) \
  )) \
  OR (c.audience = 'program' AND ( \
    NULLIF(c.audience_filter->>'program_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM student_profiles sp WHERE sp.tenant_id = c.tenant_id AND sp.user_id = $2 AND sp.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM batch_enrollments be JOIN batches b ON b.id = be.batch_id WHERE be.tenant_id = c.tenant_id AND be.user_id = $2 AND be.status = 'active' AND b.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN batches b ON b.id = sp.batch_id WHERE sp.tenant_id = c.tenant_id AND sp.user_id = $2 AND b.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
  )) \
  OR (c.audience = 'campus' AND ( \
    NULLIF(c.audience_filter->>'campus_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM batch_enrollments be JOIN batches b ON b.id = be.batch_id WHERE be.tenant_id = c.tenant_id AND be.user_id = $2 AND be.status = 'active' AND b.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN batches b ON b.id = sp.batch_id WHERE sp.tenant_id = c.tenant_id AND sp.user_id = $2 AND b.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM student_profiles sp JOIN programs p ON p.id = sp.program_id WHERE sp.tenant_id = c.tenant_id AND sp.user_id = $2 AND p.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
  ))";

const PARENT_TARGET_SQL: &str = "\
  c.audience IN ('all','parents') \
  OR (c.audience = 'batch' AND ( \
    NULLIF(c.audience_filter->>'batch_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND be.status = 'active' AND be.batch_id = CASE WHEN c.audience_filter->>'batch_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'batch_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND sp.batch_id = CASE WHEN c.audience_filter->>'batch_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'batch_id')::uuid ELSE NULL END) \
  )) \
  OR (c.audience = 'program' AND ( \
    NULLIF(c.audience_filter->>'program_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND sp.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id JOIN batches b ON b.id = be.batch_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND be.status = 'active' AND b.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN batches b ON b.id = sp.batch_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND b.program_id = CASE WHEN c.audience_filter->>'program_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'program_id')::uuid ELSE NULL END) \
  )) \
  OR (c.audience = 'campus' AND ( \
    NULLIF(c.audience_filter->>'campus_id','') IS NULL \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN batch_enrollments be ON be.user_id = pl.student_user_id AND be.tenant_id = pl.tenant_id JOIN batches b ON b.id = be.batch_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND be.status = 'active' AND b.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN batches b ON b.id = sp.batch_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND b.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
    OR EXISTS (SELECT 1 FROM parent_links pl JOIN student_profiles sp ON sp.user_id = pl.student_user_id AND sp.tenant_id = pl.tenant_id JOIN programs p ON p.id = sp.program_id WHERE pl.parent_user_id = $2 AND pl.tenant_id = c.tenant_id AND p.campus_id = CASE WHEN c.audience_filter->>'campus_id' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' THEN (c.audience_filter->>'campus_id')::uuid ELSE NULL END) \
  ))";

async fn list_circulars(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListCircularsQuery>,
) -> Result<Json<Vec<CircularDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if is_circular_writer(&ctx) {
        // Publishers see everything (drafts included), newest first.
        let status = opt_enum(q.status, "status", CIRCULAR_STATUSES)?;
        sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {CIRCULAR_COLS}
               FROM circulars c
              WHERE c.tenant_id = $1
                AND ($2::text IS NULL OR c.status = $2)
              ORDER BY c.created_at DESC, c.id DESC
              LIMIT $4 OFFSET $5"
        )))
        .bind(tenant)
        .bind(status)
        .bind(ctx.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else if is_staff(&ctx) || ctx.has_capability(core_types::Capability::Grade) {
        // Staff non-writers see every published notice (no cohort filter).
        sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {CIRCULAR_COLS}
               FROM circulars c
              WHERE c.tenant_id = $1
                AND c.status = 'published'
                AND ($2::uuid IS NOT NULL)
              ORDER BY c.published_at DESC NULLS LAST, c.created_at DESC
              LIMIT $4 OFFSET $5"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(ctx.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        let learner = is_learner(&ctx);
        let parent = is_parent_caller(&ctx);
        // $1 tenant, $2 caller (cohort checks), $3 caller (is_read),
        // $4 limit, $5 offset.
        let predicate: String = if learner && parent {
            format!("({STUDENT_TARGET_SQL}) OR ({PARENT_TARGET_SQL})")
        } else if learner {
            STUDENT_TARGET_SQL.to_string()
        } else if parent {
            PARENT_TARGET_SQL.to_string()
        } else {
            // Role-less members see only org-wide notices.
            "c.audience = 'all' AND ($2::uuid IS NOT NULL)".to_string()
        };
        sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {CIRCULAR_COLS}
               FROM circulars c
              WHERE c.tenant_id = $1
                AND c.status = 'published'
                AND ({predicate})
              ORDER BY c.published_at DESC NULLS LAST, c.created_at DESC
              LIMIT $4 OFFSET $5"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(ctx.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_circular(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    caller: Uuid,
    id: Uuid,
) -> Result<Option<CircularDto>, ApiError> {
    sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {CIRCULAR_COLS} FROM circulars c
          WHERE c.id = $1 AND c.tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .bind(caller)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// Sync audience-type gate (no cohort resolution). Targeted audiences still
/// need the async per-caller check in `is_circular_visible_to_caller`; this
/// helper preserves the old NotFound-vs-Forbidden mapping for drafts and
/// out-of-role audiences.
fn check_circular_visible(ctx: &RequestContext, c: &CircularDto) -> Result<(), ApiError> {
    if is_circular_writer(ctx) {
        return Ok(());
    }
    if c.status != "published" {
        return Err(ApiError::NotFound);
    }
    if !visible_audiences(ctx).contains(&c.audience) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// Full visibility gate for single-row reads (get/read-receipt): audience-type
/// plus targeted `audience_filter` cohort match. Drafts stay NotFound for
/// non-writers; visible-type but wrong-cohort rows are Forbidden.
async fn check_circular_visible_full(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    ctx: &RequestContext,
    c: &CircularDto,
) -> Result<(), ApiError> {
    // Preserve the legacy status/audience error mapping first.
    check_circular_visible(ctx, c)?;
    if is_circular_writer(ctx) {
        return Ok(());
    }
    // Staff non-writers see all published (list parity).
    if is_staff(ctx) || ctx.has_capability(core_types::Capability::Grade) {
        return Ok(());
    }
    if is_circular_visible_to_caller(tx, tenant, ctx, c).await? {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn get_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CircularDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_circular_visible_full(&mut tx, tenant, &ctx, &row).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchCircular>,
) -> Result<Json<CircularDto>, ApiError> {
    require_circular_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Only drafts are editable; publishing/archiving have their own routes.
    if cur.status != "draft" {
        return Err(ApiError::Validation("only_drafts_editable".into()));
    }
    // Authors edit their own drafts; org managers may edit anyone's.
    if cur.published_by != ctx.user_id && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    let title = body
        .title
        .as_deref()
        .map(|v| req_title(v, "title", MAX_CIRCULAR_TITLE))
        .transpose()?
        .unwrap_or(cur.title);
    let body_html = body
        .body_html
        .as_deref()
        .map(|v| {
            if v.trim().is_empty() {
                return Err(ApiError::Validation("body_required".into()));
            }
            if v.chars().count() > MAX_CIRCULAR_BODY {
                return Err(ApiError::Validation("body_too_long".into()));
            }
            Ok(clean_markdown(v.trim(), MAX_CIRCULAR_BODY))
        })
        .transpose()?
        .unwrap_or(cur.body_html);
    let audience = body
        .audience
        .as_deref()
        .map(|v| req_enum(v, "audience", CIRCULAR_AUDIENCES))
        .transpose()?
        .unwrap_or(cur.audience);
    // Validate the RESOLVED pair: switching a draft to a targeted audience
    // without supplying a filter must 422 rather than silently inherit the
    // previous (untargeted) filter and go tenant-wide.
    let filter = body.audience_filter.unwrap_or(cur.audience_filter);
    let audience_filter = req_audience_filter(&audience, &filter)?;
    let priority = body
        .priority
        .as_deref()
        .map(|v| req_enum(v, "priority", CIRCULAR_PRIORITIES))
        .transpose()?
        .unwrap_or(cur.priority);

    let row = sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
        "WITH upd AS (
            UPDATE circulars
               SET title = $4, body_html = $5, audience = $6,
                   audience_filter = $7, priority = $8, updated_at = now()
             WHERE id = $1 AND tenant_id = $2
            RETURNING id, tenant_id, title, body_html, audience, audience_filter,
                      published_by, published_at, status, priority,
                      created_at, updated_at
        )
        SELECT {CIRCULAR_COLS} FROM upd c"
    )))
    .bind(id)
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(&title)
    .bind(&body_html)
    .bind(&audience)
    .bind(&audience_filter)
    .bind(&priority)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    require_circular_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if cur.published_by != ctx.user_id && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    // Published notices must be archived first so read receipts aren't silently
    // lost; drafts/archived rows carry no such obligation.
    if cur.status == "published" {
        return Err(ApiError::Validation("archive_before_delete".into()));
    }
    sqlx::query("DELETE FROM circulars WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CircularDto>, ApiError> {
    require_circular_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if cur.status != "draft" {
        return Err(ApiError::Validation("only_drafts_publishable".into()));
    }
    // A targeted audience must name its target before it goes out — drafts
    // stored before the PATCH-side check existed cannot be published untargeted.
    req_audience_filter(&cur.audience, &cur.audience_filter)?;
    let row = sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
        "WITH upd AS (
            UPDATE circulars
               SET status = 'published', published_at = now(), updated_at = now()
             WHERE id = $1 AND tenant_id = $2
            RETURNING id, tenant_id, title, body_html, audience, audience_filter,
                      published_by, published_at, status, priority,
                      created_at, updated_at
        )
        SELECT {CIRCULAR_COLS} FROM upd c"
    )))
    .bind(id)
    .bind(tenant)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    // Best-effort fan-out to the targeted audience. The circular is already
    // committed, so a notify failure must never fail the POST — and the loop is
    // detached so a large audience cannot hold the request (or its pool
    // connection) open for the whole fan-out.
    let notice = CircularNotice::from_dto(tenant, &row);
    tokio::spawn(async move {
        notify_circular_audience(&s, notice).await;
    });
    Ok(Json(row))
}

async fn archive_circular(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<CircularDto>, ApiError> {
    require_circular_write(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if cur.status != "published" {
        return Err(ApiError::Validation("only_published_archivable".into()));
    }
    let row = sqlx::query_as::<_, CircularDto>(sqlx::AssertSqlSafe(format!(
        "WITH upd AS (
            UPDATE circulars
               SET status = 'archived', updated_at = now()
             WHERE id = $1 AND tenant_id = $2
            RETURNING id, tenant_id, title, body_html, audience, audience_filter,
                      published_by, published_at, status, priority,
                      created_at, updated_at
        )
        SELECT {CIRCULAR_COLS} FROM upd c"
    )))
    .bind(id)
    .bind(tenant)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn mark_circular_read(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_circular(&mut tx, tenant, ctx.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_circular_visible_full(&mut tx, tenant, &ctx, &cur).await?;
    sqlx::query(
        "INSERT INTO circular_reads (circular_id, tenant_id, user_id)
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(tenant)
    .bind(ctx.user_id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct CircularUnreadCount {
    pub count: i64,
}

async fn circular_unread_count(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<CircularUnreadCount>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Publishers see drafts in the list, but an unpublished (or archived)
    // notice is not "unread" — every branch counts the same published
    // population. `is_circular_writer` is a subset of `is_staff`, so the
    // staff branch already covers publishers.
    let count: i64 = if is_staff(&ctx) || ctx.has_capability(core_types::Capability::Grade) {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM circulars c
              WHERE c.tenant_id = $1
                AND c.status = 'published'
                AND NOT EXISTS (SELECT 1 FROM circular_reads r
                                 WHERE r.circular_id = c.id AND r.user_id = $2)",
        )
        .bind(tenant)
        .bind(ctx.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        let learner = is_learner(&ctx);
        let parent = is_parent_caller(&ctx);
        // $1 tenant, $2 caller (cohort checks + unread probe).
        let predicate: String = if learner && parent {
            format!("({STUDENT_TARGET_SQL}) OR ({PARENT_TARGET_SQL})")
        } else if learner {
            STUDENT_TARGET_SQL.to_string()
        } else if parent {
            PARENT_TARGET_SQL.to_string()
        } else {
            "c.audience = 'all'".to_string()
        };
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM circulars c
              WHERE c.tenant_id = $1
                AND c.status = 'published'
                AND ({predicate})
                AND NOT EXISTS (SELECT 1 FROM circular_reads r
                                 WHERE r.circular_id = c.id AND r.user_id = $2)"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(CircularUnreadCount { count }))
}

/// Owned snapshot of a freshly published circular, so the fan-out can run in a
/// detached task without borrowing the request's DTO.
struct CircularNotice {
    tenant_id: Uuid,
    title: String,
    body_html: String,
    audience: String,
    audience_filter: Value,
    published_by: Uuid,
}

impl CircularNotice {
    fn from_dto(tenant_id: Uuid, dto: &CircularDto) -> Self {
        Self {
            tenant_id,
            title: dto.title.clone(),
            body_html: dto.body_html.clone(),
            audience: dto.audience.clone(),
            audience_filter: dto.audience_filter.clone(),
            published_by: dto.published_by,
        }
    }
}

/// Best-effort "new circular" notification to the members who can actually see
/// the notice: role-wide audiences fan out by `tenant_memberships.role`, while
/// `batch`/`program`/`campus` additionally require the same cohort match the
/// read paths enforce, so a subject line never reaches a 403'd recipient. The
/// recipient list is capped at `MAX_NOTIFY_RECIPIENTS`. NEVER returns/
/// propagates an error.
async fn notify_circular_audience(state: &AppState, notice: CircularNotice) {
    let CircularNotice {
        tenant_id,
        title,
        body_html,
        audience,
        audience_filter,
        published_by,
    } = notice;
    // A targeted circular whose filter id is not a UUID resolves to NULL in
    // every read path, so it is visible to nobody: fanning out role-wide here
    // would push the title + preview to an audience that gets a 403 on it.
    if circular_target_unresolvable(&audience, &audience_filter) {
        return;
    }
    let mut tx = match db::begin_with_context(&state.pool, published_by, Some(tenant_id)).await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::warn!(error = %e, "notify_circular_audience: tx failed");
            return;
        }
    };
    let lookup: Result<Vec<Uuid>, sqlx::Error> =
        match notify_cohort_sql(&audience, &audience_filter) {
            Some((predicate, target)) => {
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT tm.user_id FROM tenant_memberships tm
                      WHERE tm.tenant_id = $1 AND tm.status = 'active'
                        AND ({predicate})
                      ORDER BY tm.user_id
                      LIMIT $3"
                )))
                .bind(tenant_id)
                .bind(target)
                .bind(MAX_NOTIFY_RECIPIENTS)
                .fetch_all(&mut *tx)
                .await
            }
            None => {
                sqlx::query_scalar(
                    "SELECT tm.user_id FROM tenant_memberships tm
                      WHERE tm.tenant_id = $1 AND tm.status = 'active'
                        AND tm.role = ANY($2)
                      ORDER BY tm.user_id
                      LIMIT $3",
                )
                .bind(tenant_id)
                .bind(audience_roles(&audience))
                .bind(MAX_NOTIFY_RECIPIENTS)
                .fetch_all(&mut *tx)
                .await
            }
        };
    let ids: Vec<Uuid> = match lookup {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!(error = %e, "notify_circular_audience: member lookup failed");
            return;
        }
    };
    if tx.commit().await.is_err() {
        return;
    }
    // The body (already `clean_markdown`ed, so plain text) is what a recipient
    // needs in the preview; the title stays the notification title.
    let preview = body_preview(&body_html);
    for user_id in ids {
        if user_id == published_by {
            continue;
        }
        crate::services::notifications::notify(
            &state.pool,
            state.email_notifier.as_ref(),
            state.push_sender.as_ref(),
            tenant_id,
            user_id,
            "circular_published",
            &title,
            Some(&preview),
            None,
        )
        .await;
    }
}

// ===========================================================================
// PTM slots + bookings
// ===========================================================================

const SLOT_STATUSES: &[&str] = &["open", "closed", "cancelled"];
const BOOKING_STATUSES: &[&str] = &["booked", "attended", "cancelled", "no_show"];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PtmSlotDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub title: String,
    pub batch_id: Option<Uuid>,
    pub teacher_id: Uuid,
    pub slot_on: chrono::DateTime<chrono::Utc>,
    pub duration_mins: i32,
    pub capacity: i32,
    pub location: Option<String>,
    pub status: String,
    pub booked_count: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const SLOT_COLS: &str = "s.id, s.tenant_id, s.title, s.batch_id, s.teacher_id,
    s.slot_on, s.duration_mins, s.capacity, s.location, s.status,
    (SELECT COUNT(*) FROM ptm_bookings b
      WHERE b.slot_id = s.id AND b.status = 'booked') AS booked_count,
    s.created_at, s.updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PtmBookingDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slot_id: Uuid,
    pub student_profile_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub booked_by: Uuid,
    pub status: String,
    pub notes: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const BOOKING_COLS: &str = "id, tenant_id, slot_id, student_profile_id, parent_id,
    booked_by, status, notes, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateSlot {
    pub title: String,
    pub batch_id: Option<Uuid>,
    pub teacher_id: Option<Uuid>,
    pub slot_on: chrono::DateTime<chrono::Utc>,
    pub duration_mins: i32,
    pub capacity: i32,
    pub location: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchSlot {
    pub title: Option<String>,
    pub slot_on: Option<chrono::DateTime<chrono::Utc>>,
    pub duration_mins: Option<i32>,
    pub capacity: Option<i32>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub location: Option<Option<String>>,
    pub status: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ListSlotsQuery {
    #[serde(flatten)]
    pub page: Pagination,
    pub status: Option<String>,
    pub batch_id: Option<Uuid>,
    pub teacher_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct BookSlotBody {
    pub student_profile_id: Uuid,
    pub notes: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ListBookingsQuery {
    #[serde(flatten)]
    pub page: Pagination,
    pub slot_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateBookingBody {
    pub status: String,
}

fn booking_transition_ok(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("booked", "attended") | ("booked", "cancelled") | ("booked", "no_show")
    )
}

async fn fetch_slot(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<PtmSlotDto>, ApiError> {
    sqlx::query_as::<_, PtmSlotDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {SLOT_COLS} FROM ptm_slots s WHERE s.id = $1 AND s.tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateSlot>,
) -> Result<Json<PtmSlotDto>, ApiError> {
    require_ptm_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let title = req_title(&body.title, "title", 300)?;
    if !(5..=480).contains(&body.duration_mins) {
        return Err(ApiError::Validation("duration_mins_out_of_range".into()));
    }
    if !(1..=100_000).contains(&body.capacity) {
        return Err(ApiError::Validation("capacity_out_of_range".into()));
    }
    let location = body
        .location
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| clean_text(v, 300));
    let teacher_id = body.teacher_id.unwrap_or(ctx.user_id);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // batch_id / teacher_id FKs are enforced by Postgres; integrity_err maps a
    // dangling reference to 422 `reference_not_found`.
    let row = sqlx::query_as::<_, PtmSlotDto>(sqlx::AssertSqlSafe(format!(
        "WITH ins AS (
            INSERT INTO ptm_slots
                (tenant_id, title, batch_id, teacher_id, slot_on,
                 duration_mins, capacity, location)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING id, tenant_id, title, batch_id, teacher_id, slot_on,
                      duration_mins, capacity, location, status,
                      created_at, updated_at
        )
        SELECT {SLOT_COLS} FROM ins s"
    )))
    .bind(tenant)
    .bind(&title)
    .bind(body.batch_id)
    .bind(teacher_id)
    .bind(body.slot_on)
    .bind(body.duration_mins)
    .bind(body.capacity)
    .bind(location)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_slots(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListSlotsQuery>,
) -> Result<Json<Vec<PtmSlotDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let status = opt_enum(q.status, "status", SLOT_STATUSES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Learners/parents only ever see open windows; staff may filter freely.
    let rows = if is_staff(&ctx) || require_ptm_manage(&ctx).is_ok() {
        sqlx::query_as::<_, PtmSlotDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {SLOT_COLS} FROM ptm_slots s
              WHERE s.tenant_id = $1
                AND ($2::text IS NULL OR s.status = $2)
                AND ($3::uuid IS NULL OR s.batch_id = $3)
                AND ($4::uuid IS NULL OR s.teacher_id = $4)
              ORDER BY s.slot_on ASC
              LIMIT $5 OFFSET $6"
        )))
        .bind(tenant)
        .bind(status)
        .bind(q.batch_id)
        .bind(q.teacher_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        sqlx::query_as::<_, PtmSlotDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {SLOT_COLS} FROM ptm_slots s
              WHERE s.tenant_id = $1
                AND s.status = 'open'
                AND ($2::uuid IS NULL OR s.batch_id = $2)
              ORDER BY s.slot_on ASC
              LIMIT $3 OFFSET $4"
        )))
        .bind(tenant)
        .bind(q.batch_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<PtmSlotDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_slot(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if row.status != "open" && !is_staff(&ctx) && require_ptm_manage(&ctx).is_err() {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchSlot>,
) -> Result<Json<PtmSlotDto>, ApiError> {
    require_ptm_manage(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let status = opt_enum(body.status, "status", SLOT_STATUSES)?;
    if let Some(d) = body.duration_mins {
        if !(5..=480).contains(&d) {
            return Err(ApiError::Validation("duration_mins_out_of_range".into()));
        }
    }
    if let Some(c) = body.capacity {
        if !(1..=100_000).contains(&c) {
            return Err(ApiError::Validation("capacity_out_of_range".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_slot(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // The slot owner (teacher) or an org manager may edit; other teachers may not.
    if cur.teacher_id != ctx.user_id && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    if let Some(c) = body.capacity {
        if (c as i64) < cur.booked_count {
            return Err(ApiError::Validation("capacity_below_booked_count".into()));
        }
    }
    let title = body
        .title
        .as_deref()
        .map(|v| req_title(v, "title", 300))
        .transpose()?
        .unwrap_or(cur.title);
    // `location` is a double-option: absent keeps the current value, explicit
    // null (or a blank string) clears it. COALESCE cannot express that, so the
    // presence flag drives a CASE (mirrors `dunning_rules.max_days`).
    let location_present = body.location.is_some();
    let location_raw = body.location.unwrap_or(None);
    let location = location_raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clean_text(s, 300));

    let row = sqlx::query_as::<_, PtmSlotDto>(sqlx::AssertSqlSafe(format!(
        "WITH upd AS (
            UPDATE ptm_slots
               SET title = $3,
                   slot_on = COALESCE($4, slot_on),
                   duration_mins = COALESCE($5, duration_mins),
                   capacity = COALESCE($6, capacity),
                   location = CASE WHEN $7::bool THEN $8 ELSE location END,
                   status = COALESCE($9, status),
                   updated_at = now()
             WHERE id = $1 AND tenant_id = $2
            RETURNING id, tenant_id, title, batch_id, teacher_id, slot_on,
                      duration_mins, capacity, location, status,
                      created_at, updated_at
        )
        SELECT {SLOT_COLS} FROM upd s"
    )))
    .bind(id)
    .bind(tenant)
    .bind(&title)
    .bind(body.slot_on)
    .bind(body.duration_mins)
    .bind(body.capacity)
    .bind(location_present)
    .bind(location)
    .bind(status.unwrap_or(cur.status))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn book_slot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<BookSlotBody>,
) -> Result<Json<PtmBookingDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let notes = body
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| clean_text(v, 2000))
        .unwrap_or_default();
    // Parents booking for a child are recorded so staff can tell who to expect.
    let parent_id = if ctx.has_capability(core_types::Capability::ParentRead) {
        Some(ctx.user_id)
    } else {
        None
    };

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let slot = fetch_slot(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if slot.status != "open" {
        return Err(ApiError::Conflict("slot_not_open".into()));
    }
    // Families may only book for a student they ARE or are linked to as a
    // parent, and (when the slot is batch-scoped) only for a student in that
    // batch — either via the SIS profile or an active enrolment. Staff book on
    // anyone's behalf. Mirrors the parent_links probe in `erp_optimize`.
    if !(is_staff(&ctx) || require_ptm_manage(&ctx).is_ok()) {
        let owns: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM student_profiles sp
                 LEFT JOIN parent_links pl
                        ON pl.tenant_id = sp.tenant_id
                       AND pl.student_user_id = sp.user_id
                 WHERE sp.tenant_id = $1
                   AND sp.id = $2
                   AND (sp.user_id = $3 OR pl.parent_user_id = $3)
                   AND ($4::uuid IS NULL
                        OR sp.batch_id = $4
                        OR EXISTS (SELECT 1 FROM batch_enrollments be
                                    WHERE be.tenant_id = sp.tenant_id
                                      AND be.user_id = sp.user_id
                                      AND be.status = 'active'
                                      AND be.batch_id = $4))
             )",
        )
        .bind(tenant)
        .bind(body.student_profile_id)
        .bind(ctx.user_id)
        .bind(slot.batch_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !owns {
            return Err(ApiError::Forbidden);
        }
    }
    // Atomic capacity guard: the slot row is locked (FOR UPDATE) and the
    // INSERT only happens when booked_count < capacity, so concurrent books
    // cannot oversell. The partial-unique index additionally rejects a second
    // active booking for the same student in this slot (mapped to 409 below).
    let row = sqlx::query_as::<_, PtmBookingDto>(
        "WITH slot AS (
            SELECT id, capacity FROM ptm_slots
             WHERE id = $1 AND tenant_id = $2 AND status = 'open' FOR UPDATE
        ),
        cnt AS (
            SELECT COUNT(*)::int AS n FROM ptm_bookings
             WHERE slot_id = $1 AND status = 'booked'
        ),
        ins AS (
            INSERT INTO ptm_bookings
                (tenant_id, slot_id, student_profile_id, parent_id, booked_by,
                 status, notes)
            SELECT $2, $1, $3, $4, $5, 'booked', $6
              FROM slot, cnt
             WHERE cnt.n < slot.capacity
            RETURNING id, tenant_id, slot_id, student_profile_id, parent_id,
                      booked_by, status, notes, created_at, updated_at
        )
        SELECT id, tenant_id, slot_id, student_profile_id, parent_id,
               booked_by, status, notes, created_at, updated_at
          FROM ins",
    )
    .bind(id)
    .bind(tenant)
    .bind(body.student_profile_id)
    .bind(parent_id)
    .bind(ctx.user_id)
    .bind(&notes)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(dbe) = &e {
            if dbe.code().as_deref() == Some("23505") {
                return ApiError::Conflict("already_booked".into());
            }
        }
        integrity_err(e, false)
    })?
    .ok_or_else(|| ApiError::Conflict("slot_full".into()))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_bookings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListBookingsQuery>,
) -> Result<Json<Vec<PtmBookingDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let status = opt_enum(q.status, "status", BOOKING_STATUSES)?;
    let staff = is_staff(&ctx) || require_ptm_manage(&ctx).is_ok();
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if staff {
        sqlx::query_as::<_, PtmBookingDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {BOOKING_COLS} FROM ptm_bookings
              WHERE tenant_id = $1
                AND ($2::uuid IS NULL OR slot_id = $2)
                AND ($3::text IS NULL OR status = $3)
              ORDER BY created_at DESC
              LIMIT $4 OFFSET $5"
        )))
        .bind(tenant)
        .bind(q.slot_id)
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        // Learners see bookings they made; parents see bookings they made or
        // that name them as the booking parent.
        sqlx::query_as::<_, PtmBookingDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {BOOKING_COLS} FROM ptm_bookings
              WHERE tenant_id = $1
                AND (booked_by = $2 OR parent_id = $2)
                AND ($3::uuid IS NULL OR slot_id = $3)
                AND ($4::text IS NULL OR status = $4)
              ORDER BY created_at DESC
              LIMIT $5 OFFSET $6"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(q.slot_id)
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_booking(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<PtmBookingDto>, ApiError> {
    sqlx::query_as::<_, PtmBookingDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {BOOKING_COLS} FROM ptm_bookings WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn update_booking(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateBookingBody>,
) -> Result<Json<PtmBookingDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let to = req_enum(&body.status, "status", BOOKING_STATUSES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_booking(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !booking_transition_ok(&cur.status, &to) {
        return Err(ApiError::Validation("invalid_booking_transition".into()));
    }
    let staff = is_staff(&ctx) || require_ptm_manage(&ctx).is_ok();
    if staff {
        // Staff may mark attendance / no-shows / cancellations.
    } else if cur.booked_by == ctx.user_id || cur.parent_id == Some(ctx.user_id) {
        // Families may only cancel their own booking.
        if to != "cancelled" {
            return Err(ApiError::Forbidden);
        }
    } else {
        return Err(ApiError::Forbidden);
    }
    let row = sqlx::query_as::<_, PtmBookingDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE ptm_bookings SET status = $3, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {BOOKING_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(&to)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ===========================================================================
// Grievances
// ===========================================================================

const GRIEVANCE_CATEGORIES: &[&str] = &[
    "academic",
    "fees",
    "transport",
    "bullying",
    "facility",
    "other",
];
const GRIEVANCE_PRIORITIES: &[&str] = &["low", "normal", "high", "urgent"];
const GRIEVANCE_STATUSES: &[&str] = &["open", "in_review", "resolved", "closed", "reopened"];

/// Allowed status transitions. Raisers may only reopen a resolved ticket;
/// every other move is staff-only (enforced in the handler).
fn grievance_transition_ok(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("open", "in_review")
            | ("open", "closed")
            | ("in_review", "open")
            | ("in_review", "resolved")
            | ("in_review", "closed")
            | ("resolved", "closed")
            | ("resolved", "reopened")
            | ("closed", "reopened")
            | ("reopened", "in_review")
            | ("reopened", "closed")
    )
}

fn new_ticket_no() -> String {
    format!(
        "GRV-{}",
        &Uuid::new_v4().simple().to_string()[..12].to_uppercase()
    )
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct GrievanceDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub ticket_no: String,
    pub raised_by: Uuid,
    pub category: String,
    pub subject: String,
    pub description: String,
    pub priority: String,
    pub status: String,
    pub assigned_to: Option<Uuid>,
    pub sla_due_on: Option<chrono::NaiveDate>,
    pub resolved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const GRIEVANCE_COLS: &str = "id, tenant_id, ticket_no, raised_by, category,
    subject, description, priority, status, assigned_to, sla_due_on,
    resolved_at, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct GrievanceCommentDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub grievance_id: Uuid,
    pub author_id: Uuid,
    pub body: String,
    pub is_internal: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
pub struct RaiseGrievance {
    pub category: String,
    pub subject: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_grievance_priority")]
    pub priority: String,
    pub sla_due_on: Option<chrono::NaiveDate>,
}

fn default_grievance_priority() -> String {
    "normal".to_string()
}

#[derive(Deserialize, Default)]
pub struct ListGrievancesQuery {
    #[serde(flatten)]
    pub page: Pagination,
    pub status: Option<String>,
    pub category: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchGrievance {
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub assigned_to: Option<Option<Uuid>>,
    pub priority: Option<String>,
    pub category: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub sla_due_on: Option<Option<chrono::NaiveDate>>,
}

#[derive(Deserialize)]
pub struct SetStatusBody {
    pub status: String,
}

#[derive(Deserialize)]
pub struct AddCommentBody {
    pub body: String,
    #[serde(default)]
    pub is_internal: bool,
}

async fn fetch_grievance(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<GrievanceDto>, ApiError> {
    sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {GRIEVANCE_COLS} FROM grievances WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// Raisers see their own tickets (plus ones assigned to them); staff see all.
fn check_grievance_visible(ctx: &RequestContext, g: &GrievanceDto) -> Result<(), ApiError> {
    if is_staff(ctx) || g.raised_by == ctx.user_id || g.assigned_to == Some(ctx.user_id) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn raise_grievance(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<RaiseGrievance>,
) -> Result<Json<GrievanceDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let category = req_enum(&body.category, "category", GRIEVANCE_CATEGORIES)?;
    let subject = req_title(&body.subject, "subject", 300)?;
    if body.description.chars().count() > 10_000 {
        return Err(ApiError::Validation("description_too_long".into()));
    }
    let priority = req_enum(&body.priority, "priority", GRIEVANCE_PRIORITIES)?;
    let description = clean_markdown(body.description.trim(), 10_000);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // ticket_no is UNIQUE per tenant; retry on the (vanishingly unlikely)
    // random collision. ON CONFLICT DO NOTHING returns zero rows instead of
    // raising 23505, so a retry does not run inside an aborted transaction.
    let mut inserted: Option<GrievanceDto> = None;
    for _ in 0..3 {
        let ticket_no = new_ticket_no();
        inserted = sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO grievances
                (tenant_id, ticket_no, raised_by, category, subject,
                 description, priority, sla_due_on)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (tenant_id, ticket_no) DO NOTHING
             RETURNING {GRIEVANCE_COLS}"
        )))
        .bind(tenant)
        .bind(&ticket_no)
        .bind(ctx.user_id)
        .bind(&category)
        .bind(&subject)
        .bind(&description)
        .bind(&priority)
        .bind(body.sla_due_on)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, false))?;
        if inserted.is_some() {
            break;
        }
    }
    let Some(row) = inserted else {
        return Err(ApiError::Conflict("ticket_no_unavailable".into()));
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_grievances(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListGrievancesQuery>,
) -> Result<Json<Vec<GrievanceDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let status = opt_enum(q.status, "status", GRIEVANCE_STATUSES)?;
    let category = opt_enum(q.category, "category", GRIEVANCE_CATEGORIES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if is_staff(&ctx) {
        sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {GRIEVANCE_COLS} FROM grievances
              WHERE tenant_id = $1
                AND ($2::text IS NULL OR status = $2)
                AND ($3::text IS NULL OR category = $3)
              ORDER BY created_at DESC
              LIMIT $4 OFFSET $5"
        )))
        .bind(tenant)
        .bind(status)
        .bind(category)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {GRIEVANCE_COLS} FROM grievances
              WHERE tenant_id = $1
                AND (raised_by = $2 OR assigned_to = $2)
                AND ($3::text IS NULL OR status = $3)
                AND ($4::text IS NULL OR category = $4)
              ORDER BY created_at DESC
              LIMIT $5 OFFSET $6"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(status)
        .bind(category)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_grievance(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<GrievanceDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_grievance(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_grievance_visible(&ctx, &row)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_grievance(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchGrievance>,
) -> Result<Json<GrievanceDto>, ApiError> {
    require_staff(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let priority = opt_enum(body.priority, "priority", GRIEVANCE_PRIORITIES)?;
    let category = opt_enum(body.category, "category", GRIEVANCE_CATEGORIES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_grievance(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if body.assigned_to.is_none()
        && priority.is_none()
        && category.is_none()
        && body.sla_due_on.is_none()
    {
        return Err(ApiError::Validation("no_changes".into()));
    }
    // `grievances.assigned_to` references `users(id)` and is NOT tenant-scoped,
    // so the FK alone would happily accept a user from another tenant.
    if let Some(Some(assignee)) = body.assigned_to {
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM tenant_memberships
                             WHERE tenant_id = $1 AND user_id = $2
                               AND status = 'active')",
        )
        .bind(tenant)
        .bind(assignee)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !member {
            return Err(ApiError::Validation("assignee_not_a_member".into()));
        }
    }
    // `assigned_to` / `sla_due_on` are double-options: absent keeps the current
    // value, explicit null clears it. COALESCE cannot express that.
    let row = sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE grievances
            SET assigned_to = CASE WHEN $3::bool THEN $4 ELSE assigned_to END,
                priority = COALESCE($5, priority),
                category = COALESCE($6, category),
                sla_due_on = CASE WHEN $7::bool THEN $8 ELSE sla_due_on END,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {GRIEVANCE_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(body.assigned_to.is_some())
    .bind(body.assigned_to.unwrap_or(None))
    .bind(priority.unwrap_or(cur.priority))
    .bind(category.unwrap_or(cur.category))
    .bind(body.sla_due_on.is_some())
    .bind(body.sla_due_on.unwrap_or(None))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn set_grievance_status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<SetStatusBody>,
) -> Result<Json<GrievanceDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let to = req_enum(&body.status, "status", GRIEVANCE_STATUSES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_grievance(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_grievance_visible(&ctx, &cur)?;
    if !grievance_transition_ok(&cur.status, &to) {
        return Err(ApiError::Validation("invalid_status_transition".into()));
    }
    let staff = is_staff(&ctx);
    // Only staff move tickets forward/backward; the raiser may only reopen a
    // resolved ticket (e.g. the fix didn't hold).
    if !(staff || cur.raised_by == ctx.user_id && cur.status == "resolved" && to == "reopened") {
        return Err(ApiError::Forbidden);
    }
    let resolved_at = match to.as_str() {
        "resolved" => Some(cur.resolved_at.unwrap_or_else(chrono::Utc::now)),
        "reopened" => None,
        _ => cur.resolved_at,
    };
    let row = sqlx::query_as::<_, GrievanceDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE grievances
            SET status = $3, resolved_at = $4, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {GRIEVANCE_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(&to)
    .bind(resolved_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    // Best-effort: tell the raiser when staff move their ticket (skip
    // self-moves). The status change is already committed.
    if staff && row.raised_by != ctx.user_id {
        let title = format!("Grievance {} is now {}", row.ticket_no, row.status);
        crate::services::notifications::notify(
            &s.pool,
            s.email_notifier.as_ref(),
            s.push_sender.as_ref(),
            tenant,
            row.raised_by,
            "grievance_status",
            &title,
            Some(&row.subject),
            None,
        )
        .await;
    }
    Ok(Json(row))
}

async fn list_grievance_comments(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<GrievanceCommentDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let g = fetch_grievance(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_grievance_visible(&ctx, &g)?;
    // Internal staff notes stay hidden from the raiser.
    let rows = if is_staff(&ctx) || g.assigned_to == Some(ctx.user_id) {
        sqlx::query_as::<_, GrievanceCommentDto>(
            "SELECT id, tenant_id, grievance_id, author_id, body, is_internal,
                    created_at
               FROM grievance_comments
              WHERE grievance_id = $1 AND tenant_id = $2
              ORDER BY created_at ASC",
        )
        .bind(id)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        sqlx::query_as::<_, GrievanceCommentDto>(
            "SELECT id, tenant_id, grievance_id, author_id, body, is_internal,
                    created_at
               FROM grievance_comments
              WHERE grievance_id = $1 AND tenant_id = $2 AND is_internal = false
              ORDER BY created_at ASC",
        )
        .bind(id)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn add_grievance_comment(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<AddCommentBody>,
) -> Result<Json<GrievanceCommentDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let trimmed = body.body.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation("body_required".into()));
    }
    if trimmed.chars().count() > 5000 {
        return Err(ApiError::Validation("body_too_long".into()));
    }
    // Only staff may file internal notes.
    if body.is_internal && !is_staff(&ctx) {
        return Err(ApiError::Forbidden);
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let g = fetch_grievance(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    check_grievance_visible(&ctx, &g)?;
    if g.status == "closed" {
        return Err(ApiError::Validation("grievance_closed".into()));
    }
    let clean = clean_markdown(trimmed, 5000);
    let row = sqlx::query_as::<_, GrievanceCommentDto>(
        "INSERT INTO grievance_comments
            (tenant_id, grievance_id, author_id, body, is_internal)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, tenant_id, grievance_id, author_id, body, is_internal,
                   created_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(ctx.user_id)
    .bind(&clean)
    .bind(body.is_internal)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ===========================================================================
// Document vault
// ===========================================================================

const VAULT_DOC_TYPES: &[&str] = &[
    "aadhaar",
    "birth_cert",
    "marksheet",
    "caste",
    "income",
    "address",
    "other",
];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct VaultDocDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub owner_user_id: Option<Uuid>,
    pub student_profile_id: Option<Uuid>,
    pub staff_profile_id: Option<Uuid>,
    pub doc_type: String,
    pub file_asset_id: Option<Uuid>,
    pub storage_key: String,
    pub verified: bool,
    pub verified_by: Option<Uuid>,
    pub verified_at: Option<chrono::DateTime<chrono::Utc>>,
    pub expires_on: Option<chrono::NaiveDate>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const VAULT_COLS: &str = "id, tenant_id, owner_user_id, student_profile_id,
    staff_profile_id, doc_type, file_asset_id, storage_key, verified,
    verified_by, verified_at, expires_on, created_at, updated_at";

#[derive(Deserialize)]
pub struct RegisterDoc {
    pub owner_user_id: Option<Uuid>,
    pub student_profile_id: Option<Uuid>,
    pub staff_profile_id: Option<Uuid>,
    pub doc_type: String,
    pub file_asset_id: Option<Uuid>,
    pub storage_key: String,
    pub expires_on: Option<chrono::NaiveDate>,
}

#[derive(Deserialize, Default)]
pub struct ListDocsQuery {
    #[serde(flatten)]
    pub page: Pagination,
    pub owner_user_id: Option<Uuid>,
    pub doc_type: Option<String>,
    pub verified: Option<bool>,
    pub student_profile_id: Option<Uuid>,
    pub staff_profile_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct VerifyDocBody {
    pub verified: bool,
}

fn check_doc_visible(
    ctx: &RequestContext,
    d: &VaultDocDto,
    own_staff_profile_ids: &[Uuid],
) -> Result<(), ApiError> {
    if is_vault_reader(ctx) {
        return Ok(());
    }
    if d.owner_user_id == Some(ctx.user_id) {
        return Ok(());
    }
    if d.staff_profile_id
        .is_some_and(|p| own_staff_profile_ids.contains(&p))
    {
        return Ok(());
    }
    Err(ApiError::Forbidden)
}

async fn own_staff_profile_ids(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<Vec<Uuid>, ApiError> {
    sqlx::query_scalar("SELECT id FROM staff_profiles WHERE tenant_id = $1 AND user_id = $2")
        .bind(tenant)
        .bind(user_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(internal)
}

async fn register_doc(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<RegisterDoc>,
) -> Result<Json<VaultDocDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let doc_type = req_enum(&body.doc_type, "doc_type", VAULT_DOC_TYPES)?;
    let storage_key = clean_text(body.storage_key.trim(), 1024);
    if storage_key.is_empty() {
        return Err(ApiError::Validation("storage_key_required".into()));
    }
    let staff = is_staff(&ctx);
    // Non-staff register their own documents only; profile linkage is
    // staff-curated so learners cannot attach junk links to other profiles.
    let owner_user_id = body.owner_user_id.unwrap_or(ctx.user_id);
    if !staff {
        if owner_user_id != ctx.user_id {
            return Err(ApiError::Forbidden);
        }
        if body.student_profile_id.is_some() || body.staff_profile_id.is_some() {
            return Err(ApiError::Forbidden);
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // staff_profile_id / file_asset_id FKs are enforced by Postgres;
    // integrity_err maps a dangling reference to 422 `reference_not_found`.
    let row = sqlx::query_as::<_, VaultDocDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO document_vault
            (tenant_id, owner_user_id, student_profile_id, staff_profile_id,
             doc_type, file_asset_id, storage_key, expires_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING {VAULT_COLS}"
    )))
    .bind(tenant)
    .bind(owner_user_id)
    .bind(body.student_profile_id)
    .bind(body.staff_profile_id)
    .bind(&doc_type)
    .bind(body.file_asset_id)
    .bind(&storage_key)
    .bind(body.expires_on)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_docs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListDocsQuery>,
) -> Result<Json<Vec<VaultDocDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let doc_type = opt_enum(q.doc_type, "doc_type", VAULT_DOC_TYPES)?;
    // Vault listing is front-office only (see `is_vault_reader`); teachers and
    // TAs get the owner / own-staff-profile branch below.
    let staff = is_vault_reader(&ctx);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if staff {
        sqlx::query_as::<_, VaultDocDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {VAULT_COLS} FROM document_vault
              WHERE tenant_id = $1
                AND ($2::uuid IS NULL OR owner_user_id = $2)
                AND ($3::text IS NULL OR doc_type = $3)
                AND ($4::boolean IS NULL OR verified = $4)
                AND ($5::uuid IS NULL OR student_profile_id = $5)
                AND ($6::uuid IS NULL OR staff_profile_id = $6)
              ORDER BY created_at DESC
              LIMIT $7 OFFSET $8"
        )))
        .bind(tenant)
        .bind(q.owner_user_id)
        .bind(doc_type)
        .bind(q.verified)
        .bind(q.student_profile_id)
        .bind(q.staff_profile_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        let profiles = own_staff_profile_ids(&mut tx, tenant, ctx.user_id).await?;
        sqlx::query_as::<_, VaultDocDto>(sqlx::AssertSqlSafe(format!(
            "SELECT {VAULT_COLS} FROM document_vault
              WHERE tenant_id = $1
                AND (owner_user_id = $2 OR staff_profile_id = ANY($3))
                AND ($4::text IS NULL OR doc_type = $4)
              ORDER BY created_at DESC
              LIMIT $5 OFFSET $6"
        )))
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(profiles)
        .bind(doc_type)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_doc(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<VaultDocDto>, ApiError> {
    sqlx::query_as::<_, VaultDocDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {VAULT_COLS} FROM document_vault WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn get_doc(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<VaultDocDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_doc(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let profiles = own_staff_profile_ids(&mut tx, tenant, ctx.user_id).await?;
    check_doc_visible(&ctx, &row, &profiles)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn verify_doc(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<VerifyDocBody>,
) -> Result<Json<VaultDocDto>, ApiError> {
    require_vault_verify(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_doc(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let _ = cur;
    let row = sqlx::query_as::<_, VaultDocDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE document_vault
            SET verified = $3,
                verified_by = CASE WHEN $3 THEN $4 ELSE NULL END,
                verified_at = CASE WHEN $3 THEN now() ELSE NULL END,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2
         RETURNING {VAULT_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(body.verified)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_doc(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let cur = fetch_doc(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if cur.owner_user_id != Some(ctx.user_id) && !ctx.can_manage_organization() {
        return Err(ApiError::Forbidden);
    }
    sqlx::query("DELETE FROM document_vault WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ===========================================================================
// Compliance reports
// ===========================================================================

const COMPLIANCE_TYPES: &[&str] = &["udise", "aishe", "board", "gst", "audit"];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ComplianceReportDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub report_type: String,
    pub academic_year_id: Option<Uuid>,
    pub payload: Value,
    pub generated_by: Uuid,
    pub generated_at: chrono::DateTime<chrono::Utc>,
    pub file_asset_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const REPORT_COLS: &str = "id, tenant_id, report_type, academic_year_id, payload,
    generated_by, generated_at, file_asset_id, created_at, updated_at";

#[derive(Deserialize)]
pub struct GenerateReport {
    pub report_type: String,
    pub academic_year_id: Option<Uuid>,
    #[serde(default = "default_filter")]
    pub payload: Value,
    pub file_asset_id: Option<Uuid>,
}

#[derive(Deserialize, Default)]
pub struct ListReportsQuery {
    #[serde(flatten)]
    pub page: Pagination,
    pub report_type: Option<String>,
    pub academic_year_id: Option<Uuid>,
}

fn require_compliance_generate(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_compliance_list(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

// ---------------------------------------------------------------------------
// Compliance payload builders (real aggregates, 2-4 SQL queries each).
//
// Each builder takes the caller's RLS-scoped tx (from
// `db::begin_with_context`, so `tenant_isolation` applies) plus an optional
// `academic_year_id` filter. They are `pub` so db-tests can exercise them
// without constructing a full `AppState` (pure fns over tx, no lib.rs change).
// ---------------------------------------------------------------------------

/// UDISE: enrolments by program / batch / gender x category, staff by
/// designation, rooms totals. 4 aggregate queries:
///   1. program + batch breakdowns (UNION ALL over student_profiles),
///   2. gender x category cross-tab (gender + category live in
///      `guardian` jsonb with `category` column fallback),
///   3. staff counts by designation,
///   4. rooms count + capacity + active.
pub async fn build_udise_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    // Q1: program + batch in one round-trip (UNION ALL, split in Rust).
    let prog_batch: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT 'program:' || p.code AS k, p.name AS label, COUNT(sp.id) AS n \
           FROM student_profiles sp JOIN programs p ON p.id = sp.program_id \
          WHERE sp.tenant_id = $1 \
            AND ($2::uuid IS NULL OR sp.academic_year_id = $2) \
          GROUP BY p.code, p.name \
          UNION ALL \
         SELECT 'batch:' || COALESCE(b.name, 'unassigned') AS k, \
                COALESCE(b.name, 'unassigned') AS label, COUNT(sp.id) AS n \
           FROM student_profiles sp LEFT JOIN batches b ON b.id = sp.batch_id \
          WHERE sp.tenant_id = $1 \
            AND ($2::uuid IS NULL OR sp.academic_year_id = $2) \
          GROUP BY b.name ORDER BY 1",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let mut by_program = Vec::new();
    let mut by_batch = Vec::new();
    let mut total_students: i64 = 0;
    for (k, label, n) in &prog_batch {
        if let Some(code) = k.strip_prefix("program:") {
            by_program.push(serde_json::json!({"code": code, "name": label, "count": n}));
        } else if k.starts_with("batch:") {
            by_batch.push(serde_json::json!({"batch": label, "count": n}));
        }
    }
    // Total is the program-leg sum (batch-leg double-counts the same rows).
    for v in &by_program {
        total_students += v["count"].as_i64().unwrap_or(0);
    }

    // Q2: gender x category cross-tab. Gender has no dedicated column on
    // student_profiles, so it is read from `guardian->>'gender'`; category
    // prefers the `category` column with a guardian fallback.
    let gender_cat: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT COALESCE(NULLIF(sp.guardian->>'gender', ''), 'unknown') AS gender, \
                COALESCE(NULLIF(sp.category, ''), NULLIF(sp.guardian->>'category', ''), 'unknown') AS category, \
                COUNT(*) AS n \
           FROM student_profiles sp \
          WHERE sp.tenant_id = $1 \
            AND ($2::uuid IS NULL OR sp.academic_year_id = $2) \
          GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let by_gender_category: Vec<Value> = gender_cat
        .iter()
        .map(|(g, c, n)| serde_json::json!({"gender": g, "category": c, "count": n}))
        .collect();

    // Q3: staff counts by designation.
    let staff: Vec<(String, i64)> = sqlx::query_as(
        "SELECT designation, COUNT(*) FROM staff_profiles \
          WHERE tenant_id = $1 GROUP BY designation ORDER BY designation",
    )
    .bind(tenant)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let staff_by_designation: Vec<Value> = staff
        .iter()
        .map(|(d, n)| serde_json::json!({"designation": d, "count": n}))
        .collect();

    // Q4: rooms count + capacity + active.
    let (rooms_total, rooms_capacity, rooms_active): (i64, Option<i64>, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(capacity), 0), COUNT(*) FILTER (WHERE active) \
           FROM rooms WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;

    Ok(serde_json::json!({
        "report": "udise",
        "academic_year_id": academic_year_id,
        "total_students": total_students,
        "by_program": by_program,
        "by_batch": by_batch,
        "by_gender_category": by_gender_category,
        "staff_by_designation": staff_by_designation,
        "rooms": {"total": rooms_total, "capacity": rooms_capacity.unwrap_or(0), "active": rooms_active},
    }))
}

/// AISHE: program catalogue (with duration) + live enrolments per program +
/// staff qualification coverage. 3 aggregate queries.
pub async fn build_aishe_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    // Q1: catalogue.
    let progs: Vec<(String, String, String, String, i32)> = sqlx::query_as(
        "SELECT id::text, name, code, level, duration_months FROM programs \
          WHERE tenant_id = $1 ORDER BY code",
    )
    .bind(tenant)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    // Q2: enrolments per program (LEFT JOIN keeps zero-strength programs).
    let enroll: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.code AS code, COUNT(sp.id) AS n \
           FROM programs p LEFT JOIN student_profiles sp \
             ON sp.program_id = p.id AND sp.tenant_id = $1 \
            AND ($2::uuid IS NULL OR sp.academic_year_id = $2) \
          WHERE p.tenant_id = $1 GROUP BY p.code ORDER BY p.code",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let enroll_map: std::collections::BTreeMap<String, i64> = enroll.into_iter().collect();
    let programs: Vec<Value> = progs
        .iter()
        .map(|(id, name, code, level, dur)| {
            serde_json::json!({
                "id": id, "name": name, "code": code, "level": level,
                "duration_months": dur,
                "enrollments": enroll_map.get(code).copied().unwrap_or(0),
            })
        })
        .collect();
    // Q3: staff by designation + qualification presence (qualifications is a
    // jsonb array; non-arrays count as unqualified).
    let staff: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT designation, COUNT(*), \
                COUNT(*) FILTER (WHERE jsonb_typeof(qualifications) = 'array' \
                                 AND jsonb_array_length(qualifications) > 0) \
           FROM staff_profiles WHERE tenant_id = $1 \
          GROUP BY designation ORDER BY designation",
    )
    .bind(tenant)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let staff_qual: Vec<Value> = staff
        .iter()
        .map(|(d, total, qualified)| {
            serde_json::json!({"designation": d, "total": total, "qualified": qualified})
        })
        .collect();
    Ok(serde_json::json!({
        "report": "aishe",
        "academic_year_id": academic_year_id,
        "programs": programs,
        "staff_qualifications": staff_qual,
    }))
}

/// GST: fee-invoice money totals bucketed by month plus lifetime tax.
/// 2 aggregate queries.
pub async fn build_gst_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    // Q1: monthly buckets.
    let months: Vec<(String, i64, String, String, String, String)> = sqlx::query_as(
        "SELECT to_char(date_trunc('month', created_at), 'YYYY-MM') AS month, \
                COUNT(*), COALESCE(SUM(total)::text, '0'), \
                COALESCE(SUM(payable)::text, '0'), COALESCE(SUM(paid)::text, '0'), \
                COALESCE(SUM(tax_total)::text, '0') \
           FROM invoices WHERE tenant_id = $1 \
             AND ($2::uuid IS NULL OR academic_year_id = $2) \
          GROUP BY 1 ORDER BY 1",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let by_month: Vec<Value> = months
        .iter()
        .map(|(m, n, total, payable, paid, tax)| {
            serde_json::json!({"month": m, "invoices": n, "total": total,
                               "payable": payable, "paid": paid, "tax_total": tax})
        })
        .collect();
    // Q2: lifetime totals.
    let (n, total, disc, tax, payable, paid): (i64, String, String, String, String, String) =
        sqlx::query_as(
            "SELECT COUNT(*), COALESCE(SUM(total)::text, '0'), \
                    COALESCE(SUM(discount_total)::text, '0'), \
                    COALESCE(SUM(tax_total)::text, '0'), \
                    COALESCE(SUM(payable)::text, '0'), COALESCE(SUM(paid)::text, '0') \
               FROM invoices WHERE tenant_id = $1 \
                 AND ($2::uuid IS NULL OR academic_year_id = $2)",
        )
        .bind(tenant)
        .bind(academic_year_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal)?;
    Ok(serde_json::json!({
        "report": "gst",
        "academic_year_id": academic_year_id,
        "totals": {"invoices": n, "total": total, "discount_total": disc,
                   "tax_total": tax, "payable": payable, "paid": paid},
        "by_month": by_month,
    }))
}

/// Board: report-card pass% sliced by batch (via the student's batch) and by
/// exam, plus exam/paper counts. 3 aggregate queries.
pub async fn build_board_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    // Q1: pass% by batch (students without a batch bucket to 'unassigned').
    let batches: Vec<(Option<String>, i64, i64, String)> = sqlx::query_as(
        "SELECT b.name, COUNT(rc.id), \
                COUNT(*) FILTER (WHERE rc.result = 'pass'), \
                COALESCE(AVG(rc.percentage)::text, '0') \
           FROM report_cards rc JOIN exams e ON e.id = rc.exam_id \
           JOIN student_profiles sp ON sp.id = rc.student_profile_id \
           LEFT JOIN batches b ON b.id = sp.batch_id \
          WHERE rc.tenant_id = $1 \
            AND ($2::uuid IS NULL OR e.academic_year_id = $2) \
          GROUP BY b.name ORDER BY b.name NULLS LAST",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let by_batch: Vec<Value> = batches
        .iter()
        .map(|(b, total, passed, avg)| {
            let pct = if *total > 0 {
                (*passed as f64) / (*total as f64) * 100.0
            } else {
                0.0
            };
            serde_json::json!({"batch": b.clone().unwrap_or_else(|| "unassigned".into()),
                               "total": total, "passed": passed,
                               "pass_pct": (pct * 100.0).round() / 100.0,
                               "avg_percentage": avg})
        })
        .collect();
    // Q2: pass% by exam.
    let exams: Vec<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT e.name, COUNT(rc.id), \
                COUNT(*) FILTER (WHERE rc.result = 'pass'), \
                COALESCE(AVG(rc.percentage)::text, '0') \
           FROM report_cards rc JOIN exams e ON e.id = rc.exam_id \
          WHERE rc.tenant_id = $1 \
            AND ($2::uuid IS NULL OR e.academic_year_id = $2) \
          GROUP BY e.name ORDER BY e.name",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let by_exam: Vec<Value> = exams
        .iter()
        .map(|(name, total, passed, avg)| {
            let pct = if *total > 0 {
                (*passed as f64) / (*total as f64) * 100.0
            } else {
                0.0
            };
            serde_json::json!({"exam": name, "total": total, "passed": passed,
                               "pass_pct": (pct * 100.0).round() / 100.0,
                               "avg_percentage": avg})
        })
        .collect();
    // Q3: exam + paper totals in scope.
    let (exam_count, paper_count): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM exams \
                  WHERE tenant_id = $1 \
                    AND ($2::uuid IS NULL OR academic_year_id = $2)), \
                (SELECT COUNT(*) FROM exam_papers p JOIN exams e ON e.id = p.exam_id \
                  WHERE p.tenant_id = $1 \
                    AND ($2::uuid IS NULL OR e.academic_year_id = $2))",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(serde_json::json!({
        "report": "board",
        "academic_year_id": academic_year_id,
        "exams": exam_count, "papers": paper_count,
        "by_batch": by_batch, "by_exam": by_exam,
    }))
}

/// Audit: audit-event volume by action / resource plus compliance-report
/// counts. 3 aggregate queries (year filter scopes the report counts and,
/// via the year's date window, the event counts).
pub async fn build_audit_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    // Resolve the year window when a filter is present (1 extra lookup is
    // folded into Q1's surrounding logic; the 3 aggregates below are the
    // counted queries).
    let window: Option<(chrono::NaiveDate, chrono::NaiveDate)> = if let Some(yid) = academic_year_id
    {
        sqlx::query_as(
            "SELECT starts_on, ends_on FROM academic_years \
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(yid)
        .bind(tenant)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
    } else {
        None
    };
    let (from, to): (
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = match window {
        Some((s, e)) => (
            s.and_hms_opt(0, 0, 0).map(|n| {
                chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(n, chrono::Utc)
            }),
            e.and_hms_opt(23, 59, 59).map(|n| {
                chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(n, chrono::Utc)
            }),
        ),
        None => (None, None),
    };
    // Q1: by action (top 20).
    let actions: Vec<(String, i64)> = sqlx::query_as(
        "SELECT action, COUNT(*) FROM audit_events \
          WHERE tenant_id = $1 \
            AND ($2::timestamptz IS NULL OR occurred_at >= $2) \
            AND ($3::timestamptz IS NULL OR occurred_at <= $3) \
          GROUP BY action ORDER BY COUNT(*) DESC LIMIT 20",
    )
    .bind(tenant)
    .bind(from)
    .bind(to)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    // Q2: by resource type.
    let resources: Vec<(String, i64)> = sqlx::query_as(
        "SELECT resource_type, COUNT(*) FROM audit_events \
          WHERE tenant_id = $1 \
            AND ($2::timestamptz IS NULL OR occurred_at >= $2) \
            AND ($3::timestamptz IS NULL OR occurred_at <= $3) \
          GROUP BY resource_type ORDER BY COUNT(*) DESC",
    )
    .bind(tenant)
    .bind(from)
    .bind(to)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    // Q3: compliance reports by type (year-scoped when filtered).
    let reports: Vec<(String, i64)> = sqlx::query_as(
        "SELECT report_type, COUNT(*) FROM compliance_reports \
          WHERE tenant_id = $1 \
            AND ($2::uuid IS NULL OR academic_year_id = $2) \
          GROUP BY report_type ORDER BY report_type",
    )
    .bind(tenant)
    .bind(academic_year_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(serde_json::json!({
        "report": "audit",
        "academic_year_id": academic_year_id,
        "by_action": actions.iter().map(|(a, n)| serde_json::json!({"action": a, "count": n})).collect::<Vec<_>>(),
        "by_resource": resources.iter().map(|(r, n)| serde_json::json!({"resource_type": r, "count": n})).collect::<Vec<_>>(),
        "reports_by_type": reports.iter().map(|(t, n)| serde_json::json!({"report_type": t, "count": n})).collect::<Vec<_>>(),
    }))
}

/// Dispatcher used by POST /v1/compliance-reports.
pub async fn build_compliance_payload(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    report_type: &str,
    academic_year_id: Option<Uuid>,
) -> Result<Value, ApiError> {
    match report_type {
        "udise" => build_udise_payload(tx, tenant, academic_year_id).await,
        "aishe" => build_aishe_payload(tx, tenant, academic_year_id).await,
        "board" => build_board_payload(tx, tenant, academic_year_id).await,
        "gst" => build_gst_payload(tx, tenant, academic_year_id).await,
        "audit" => build_audit_payload(tx, tenant, academic_year_id).await,
        other => Err(ApiError::Validation(format!(
            "invalid report_type '{other}'"
        ))),
    }
}

async fn generate_report(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<GenerateReport>,
) -> Result<Json<ComplianceReportDto>, ApiError> {
    require_compliance_generate(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let report_type = req_enum(&body.report_type, "report_type", COMPLIANCE_TYPES)?;
    if !body.payload.is_object() {
        return Err(ApiError::Validation("payload_must_be_object".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Real builders: the stored payload is always server-generated from live
    // aggregates (scoped to `academic_year_id` when given). Any client-sent
    // `payload` object is accepted for backward compat but ignored, so stale
    // stubs can never be persisted as filings.
    let built =
        build_compliance_payload(&mut tx, tenant, &report_type, body.academic_year_id).await?;
    // academic_year_id / file_asset_id FKs are enforced by Postgres;
    // integrity_err maps a dangling reference to 422 `reference_not_found`.
    let row = sqlx::query_as::<_, ComplianceReportDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO compliance_reports
            (tenant_id, report_type, academic_year_id, payload, generated_by,
             file_asset_id)
          VALUES ($1, $2, $3, $4, $5, $6)
          RETURNING {REPORT_COLS}"
    )))
    .bind(tenant)
    .bind(&report_type)
    .bind(body.academic_year_id)
    .bind(&built)
    .bind(ctx.user_id)
    .bind(body.file_asset_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_reports(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListReportsQuery>,
) -> Result<Json<Vec<ComplianceReportDto>>, ApiError> {
    require_compliance_list(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q.page);
    let report_type = opt_enum(q.report_type, "report_type", COMPLIANCE_TYPES)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, ComplianceReportDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {REPORT_COLS} FROM compliance_reports
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR report_type = $2)
            AND ($3::uuid IS NULL OR academic_year_id = $3)
          ORDER BY generated_at DESC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(report_type)
    .bind(q.academic_year_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_report(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ComplianceReportDto>, ApiError> {
    require_compliance_list(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, ComplianceReportDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {REPORT_COLS} FROM compliance_reports
          WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circular_audience_staff_sees_everything() {
        assert_eq!(CIRCULAR_AUDIENCES.len(), 7);
        assert!(CIRCULAR_AUDIENCES.contains(&"batch"));
        assert!(CIRCULAR_AUDIENCES.contains(&"program"));
        assert!(CIRCULAR_AUDIENCES.contains(&"campus"));
    }

    #[test]
    fn audience_role_mapping_covers_all_cohorts() {
        let owned = |roles: &[&str]| roles.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(audience_roles("all").len(), 5);
        assert_eq!(
            audience_roles("staff"),
            owned(&["org_admin", "teacher", "ta"])
        );
        assert_eq!(audience_roles("students"), owned(&["student"]));
        assert_eq!(audience_roles("parents"), owned(&["parent"]));
        // Targeted notices reach learners + their parents.
        assert_eq!(audience_roles("batch"), owned(&["student", "parent"]));
        assert_eq!(audience_roles("program"), owned(&["student", "parent"]));
        assert_eq!(audience_roles("campus"), owned(&["student", "parent"]));
    }

    #[test]
    fn grievance_transitions_follow_the_workflow() {
        assert!(grievance_transition_ok("open", "in_review"));
        assert!(grievance_transition_ok("in_review", "resolved"));
        assert!(grievance_transition_ok("resolved", "reopened"));
        assert!(grievance_transition_ok("reopened", "in_review"));
        assert!(grievance_transition_ok("closed", "reopened"));
        assert!(!grievance_transition_ok("open", "resolved"));
        assert!(!grievance_transition_ok("open", "reopened"));
        assert!(!grievance_transition_ok("resolved", "in_review"));
        assert!(!grievance_transition_ok("closed", "resolved"));
        assert!(!grievance_transition_ok("open", "open"));
    }

    #[test]
    fn booking_transitions_are_terminal_after_attendance() {
        assert!(booking_transition_ok("booked", "attended"));
        assert!(booking_transition_ok("booked", "cancelled"));
        assert!(booking_transition_ok("booked", "no_show"));
        assert!(!booking_transition_ok("attended", "cancelled"));
        assert!(!booking_transition_ok("cancelled", "booked"));
        assert!(!booking_transition_ok("no_show", "attended"));
    }

    #[test]
    fn ticket_numbers_carry_the_grv_prefix() {
        for _ in 0..10 {
            let t = new_ticket_no();
            assert!(t.starts_with("GRV-"), "{t}");
            // 12 hex chars keeps collisions negligible and stays inside the
            // column's CHECK (1..=32).
            assert_eq!(t.len(), 16, "{t}");
            assert!(t[4..].chars().all(|c| c.is_ascii_hexdigit()), "{t}");
        }
    }

    #[test]
    fn targeted_audience_requires_its_filter_key() {
        let ok = serde_json::json!({"batch_id": "11111111-1111-1111-1111-111111111111"});
        assert!(req_audience_filter("batch", &ok).is_ok());
        assert!(req_audience_filter("program", &ok).is_err());
        assert!(req_audience_filter("all", &Value::Object(Default::default())).is_ok());
        assert!(req_audience_filter("campus", &Value::Null).is_err());
    }

    #[test]
    fn notify_cohort_is_role_wide_only_for_untargeted_audiences() {
        let empty = Value::Object(Default::default());
        // Role-wide audiences fan out by role, with no cohort predicate.
        for a in ["all", "staff", "students", "parents"] {
            assert!(notify_cohort_sql(a, &empty).is_none(), "{a}");
        }
        // A targeted audience with a usable filter gets its cohort predicate.
        let batch = serde_json::json!({"batch_id": "11111111-1111-1111-1111-111111111111"});
        let (sql, target) = notify_cohort_sql("batch", &batch).expect("batch cohort");
        assert!(sql.contains("be.batch_id = $2"));
        assert_eq!(target.to_string(), "11111111-1111-1111-1111-111111111111");
        // Wrong/missing/malformed key => no cohort predicate (legacy rows stay
        // role-wide, exactly as the read paths treat them).
        assert!(notify_cohort_sql("program", &batch).is_none());
        assert!(notify_cohort_sql("campus", &empty).is_none());
        let junk = serde_json::json!({"batch_id": "not-a-uuid"});
        assert!(notify_cohort_sql("batch", &junk).is_none());
    }

    #[test]
    fn body_preview_collapses_and_truncates() {
        assert_eq!(body_preview("hello   world\n\nfoo"), "hello world foo");
        let long = "x ".repeat(200);
        let p = body_preview(&long);
        assert!(p.chars().count() <= 140);
        assert!(p.ends_with('…'));
    }
}
