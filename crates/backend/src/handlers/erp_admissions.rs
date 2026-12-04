// crates/backend/src/handlers/erp_admissions.rs
//! Phase 2 ERP expansion: SIS + Admissions CRM (admission leads + followups,
//! applications, student profiles/documents, transfer certificates).
//!
//! Auth shape mirrors `handlers::erp_foundation`: every handler extracts
//! `Extension<AuthContext>` (an alias for the `RequestContext` built by the
//! auth middleware) and scopes all reads/writes to `ctx.tenant_id` under RLS.
//! All endpoints are staff-only (`OrganizationManage` / `MembersManage` — the
//! admissions office); learners and parents have no access.
//!
//! Stage/status transitions are validated app-side (see
//! `check_lead_transition` / `apply_decision`); number series
//! (`APP-…`, `ADM-…`, `TC-…`) are allocated per tenant app-side with a
//! unique-violation retry. Mutations emit `audit_events` rows in the same
//! transaction.

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

/// Auth extractor for this module. There is no separate
/// `crate::auth::middleware::AuthContext` type — the middleware injects a
/// `RequestContext`, so this alias keeps the admissions handlers explicit
/// about which identity they authenticate with.
pub type AuthContext = RequestContext;

// ---------------------------------------------------------------------------
// Pagination + validation helpers (same shape as erp_foundation.rs)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    /// Lead stage filter (`GET /v1/admission-leads`).
    #[serde(default)]
    stage: Option<String>,
    /// Application / student status filter.
    #[serde(default)]
    status: Option<String>,
    /// Free-text search (names, numbers, email, phone).
    #[serde(default)]
    search: Option<String>,
}

fn page(q: &ListQuery) -> (i64, i64) {
    (
        q.limit.unwrap_or(50).clamp(1, 100),
        q.offset.unwrap_or(0).max(0),
    )
}

fn req_name(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(trimmed.to_string())
}

fn opt_text(
    value: Option<String>,
    max_chars: usize,
    field: &str,
) -> Result<Option<String>, ApiError> {
    match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => {
            if v.chars().count() > max_chars {
                return Err(ApiError::Validation(format!("{field}_too_long")));
            }
            Ok(Some(v.to_string()))
        }
    }
}

fn req_email(value: &str) -> Result<String, ApiError> {
    let trimmed = value.trim();
    match trimmed.split_once('@') {
        Some((local, domain))
            if !local.is_empty() && domain.contains('.') && trimmed.len() <= 320 =>
        {
            Ok(trimmed.to_string())
        }
        _ => Err(ApiError::Validation("email_invalid".into())),
    }
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

/// Map Postgres integrity errors to stable API errors: unique violations become
/// 409 `already_exists`, foreign-key violations become 422
/// `reference_not_found` (or 409 `still_referenced` on DELETE-style paths).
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

fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(dbe) if dbe.code().as_deref() == Some("23505"))
}

// ---------------------------------------------------------------------------
// Auth guards (capabilities via core-types through RequestContext)
// ---------------------------------------------------------------------------

fn active_tenant(ctx: &AuthContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Admissions/SIS staff: org management or member management (admissions
/// office). Required by every endpoint in this module.
fn require_admissions(ctx: &AuthContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    actor: Uuid,
    action: &str,
    resource_type: &str,
    resource_id: Uuid,
    metadata: Option<serde_json::Value>,
) -> Result<(), ApiError> {
    db::audit::emit_audit_event(
        tx,
        tenant,
        actor,
        action,
        resource_type,
        resource_id,
        metadata,
    )
    .await
    .map_err(internal)
}

// ---------------------------------------------------------------------------
// Shared DB helpers (RLS-scoped: callers must already hold a context tx)
// ---------------------------------------------------------------------------

/// Tenant-scoped existence probe for the Phase 1 parent tables. Table names
/// come from a closed call-site set, never from user input.
async fn require_parent(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    table: &'static str,
    id: Uuid,
) -> Result<(), ApiError> {
    debug_assert!(matches!(table, "programs" | "academic_years" | "batches"));
    let exists: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    if exists.is_none() {
        return Err(ApiError::Validation(format!("{table}_not_found")));
    }
    Ok(())
}

async fn active_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<bool, ApiError> {
    let exists: Option<bool> = sqlx::query_scalar(
        "SELECT true FROM tenant_memberships
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(tenant)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(exists.unwrap_or(false))
}

/// Enforce the tenant-wide seat cap before a seat-consuming student write.
///
/// Mirrors `db::member_invitations::create_invitation_with_seat_reservation`:
/// an already-active membership consumes no new seat (idempotent at cap);
/// otherwise the tenant row is locked and `active + pending` is compared
/// against `plan.included_seats` via `db::seats::seat_usage_in_tx`. When a
/// blocking plan is at cap, returns 409 `seat_limit_reached` — the same stable
/// code surfaced by the member-invitation flow.
async fn check_seat_available(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    if active_member(tx, tenant, user_id).await? {
        return Ok(());
    }
    crate::db::seats::lock_tenant_for_seat_mutation(tx, tenant)
        .await
        .map_err(internal)?;
    let usage = crate::db::seats::seat_usage_in_tx(tx, tenant)
        .await
        .map_err(internal)?;
    // `would_block` is true when a cap exists and `active + pending >= cap`.
    // It fails closed for any overage behavior; production only configures
    // `block` (see billing `set_overage_behavior` + DB CHECK), so this is the
    // `over cap && overage_behavior == block => 409` gate.
    if usage.would_block() {
        return Err(ApiError::Conflict(
            crate::db::seats::SEAT_LIMIT_REACHED.into(),
        ));
    }
    Ok(())
}

/// Ensure the user holds a seat in the tenant. The existing role is preserved
/// (never demoted) — only a non-active membership is reactivated. Callers must
/// run [`check_seat_available`] first in the same tx (tenant row lock held to
/// commit) so direct creates/conversions cannot bypass the plan cap enforced
/// by the member-invitation flow.
///
/// Delegates to the shared [`crate::db::seats::ensure_active_tenant_membership`]
/// so admissions obeys the same rules as invitation redemption — in particular
/// a `suspended` membership is an administrative decision and is never
/// silently reactivated here.
async fn ensure_student_membership(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    use crate::db::seats::{self, MembershipActivationOutcome as Outcome};

    let outcome = seats::ensure_active_tenant_membership(tx, tenant, user_id, "student")
        .await
        .map_err(internal)?;
    match outcome {
        Outcome::AlreadyActive | Outcome::Activated => Ok(()),
        Outcome::Suspended => Err(ApiError::Conflict("membership_suspended".into())),
        Outcome::SeatLimitReached => Err(ApiError::Conflict(seats::SEAT_LIMIT_REACHED.into())),
    }
}

#[allow(dead_code)]
async fn batch_has_space(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    batch_id: Uuid,
) -> Result<bool, ApiError> {
    let row: Option<(i64, i64)> = sqlx::query_as(
        "SELECT b.capacity,
                (SELECT COUNT(*) FROM batch_enrollments e
                  WHERE e.batch_id = b.id AND e.status = 'active')
           FROM batches b WHERE b.id = $1",
    )
    .bind(batch_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(row.is_some_and(|(capacity, active)| active < capacity))
}

/// P0 race fix: capacity-checked variant that locks the batch row BEFORE the
/// COUNT(*) and holds the lock to commit, so concurrent convert / create /
/// patch txns serialize on the batch instead of both seeing a stale count
/// and overfilling.
///
/// Lock ordering (shared with erp_foundation): batch FOR UPDATE first, then
/// tenant seat lock (`check_seat_available`). Convert/create call this first
/// and only afterwards take the tenant lock; keep that order everywhere so
/// the two flows can never deadlock.
async fn batch_has_space_locked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    batch_id: Uuid,
) -> Result<bool, ApiError> {
    let row: Option<(i32, i64)> = sqlx::query_as(
        "SELECT b.capacity,
                (SELECT COUNT(*) FROM batch_enrollments e
                  WHERE e.tenant_id = $2 AND e.batch_id = b.id AND e.status = 'active')
           FROM batches b WHERE b.id = $1 AND b.tenant_id = $2 FOR UPDATE",
    )
    .bind(batch_id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(row.is_some_and(|(capacity, active)| active < i64::from(capacity)))
}

/// The `batch_enrollments.status` a roster row is parked on when the student
/// stops attending the batch. Must stay inside the CHECK in
/// `migrations/20260911000001_erp_foundation.sql`
/// (`active | completed | dropped | transferred`).
fn roster_exit_status(profile_status: &str) -> &'static str {
    match profile_status {
        "alumni" => "completed",
        "dropped" => "dropped",
        // `tc_issued`, and a still-`active` student un-assigned from their
        // batch, both mean "no longer on this roster".
        _ => "transferred",
    }
}

/// Release every active roster row held by `user_id`.
///
/// `batch_has_space_locked` / `erp_foundation::active_enrollment_count` count
/// `batch_enrollments` rows with no join to `student_profiles.status`, so a
/// departed or un-assigned student who keeps an `active` row keeps occupying
/// batch capacity forever.
async fn release_active_enrollments(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    user_id: Uuid,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE batch_enrollments SET status = $3, updated_at = now()
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(tenant)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

fn is_tc_profile_duplicate(e: &sqlx::Error) -> bool {
    // Backstop for the TC double-issue race: UNIQUE(student_profile_id) maps
    // to 409 `tc_already_issued` (not generic `already_exists`). Matched on
    // the constraint name so auto-number retries (UNIQUE(tenant_id, tc_no))
    // still retry instead of misreporting a duplicate TC.
    if let sqlx::Error::Database(dbe) = e {
        if dbe.code().as_deref() != Some("23505") {
            return false;
        }
        if let Some(constraint) = dbe.constraint() {
            if constraint.contains("student_profile_id") {
                return true;
            }
        }
        return dbe.message().contains("student_profile_id");
    }
    false
}

/// Per-tenant human-readable number series (`APP-2026-0001`, `ADM-2026-0001`,
/// `TC-2026-0001`). Allocated from the current MAX, so callers MUST retry the
/// whole transaction on unique violation (see the convert/TC loops below).
enum SeriesKind {
    Application,
    Admission,
    Tc,
}

async fn next_series_no(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    kind: SeriesKind,
    year: i32,
    attempt: i64,
) -> Result<String, ApiError> {
    let (table, column, prefix) = match kind {
        SeriesKind::Application => ("applications", "application_no", "APP"),
        SeriesKind::Admission => ("student_profiles", "admission_no", "ADM"),
        SeriesKind::Tc => ("tc_certificates", "tc_no", "TC"),
    };
    // MAX of the numeric suffix, not COUNT: a gap (lost race, rolled-back tx,
    // or a caller-supplied explicit number above the series) must not make
    // every later allocation collide again. `prefix`/`year` contain no regex
    // metacharacters, and the anchored digit class guarantees the SUBSTRING
    // cast always sees digits. The 18-digit bound keeps `::bigint` inside
    // range: `admission_no` / `tc_no` may be caller-supplied, so an absurd
    // 30-digit suffix would otherwise raise 22003 and 500 every later
    // allocation for that tenant forever.
    let pattern = format!("^{prefix}-{year}-[0-9]{{1,18}}$");
    let highest: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COALESCE(MAX(SUBSTRING({column} FROM '[0-9]+$')::bigint), 0)
           FROM {table} WHERE tenant_id = $1 AND {column} ~ $2"
    )))
    .bind(tenant)
    .bind(&pattern)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(format!("{prefix}-{year}-{:04}", highest + 1 + attempt))
}

fn current_year() -> i32 {
    chrono::Utc::now().year()
}

// ---------------------------------------------------------------------------
// State machines
// ---------------------------------------------------------------------------

const LEAD_SOURCES: &[&str] = &["walkin", "website", "referral", "ads"];
const LEAD_STAGES: &[&str] = &[
    "new",
    "contacted",
    "counselled",
    "applied",
    "offered",
    "enrolled",
    "lost",
];
const FOLLOWUP_CHANNELS: &[&str] = &["call", "sms", "whatsapp", "email", "visit", "other"];
const APPLICATION_STATUSES: &[&str] = &[
    "submitted",
    "under_review",
    "offered",
    "accepted",
    "rejected",
    "withdrawn",
];
const PROFILE_STATUSES: &[&str] = &["active", "alumni", "tc_issued", "dropped"];

fn req_enum(value: &str, allowed: &[&str], field: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if allowed.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!("invalid_{field}")))
    }
}

/// CRM pipeline guard: forward-only with `lost` as a side exit (reopenable to
/// `contacted`). Same-stage patches are no-ops and allowed.
fn check_lead_transition(from: &str, to: &str) -> Result<(), ApiError> {
    if from == to {
        return Ok(());
    }
    let allowed = matches!(
        (from, to),
        ("new", "contacted" | "lost")
            | ("contacted", "counselled" | "lost")
            | ("counselled", "applied" | "lost")
            | ("applied", "offered" | "lost")
            | ("offered", "enrolled" | "lost")
            | ("lost", "contacted")
    );
    if allowed {
        Ok(())
    } else {
        Err(ApiError::Validation(format!(
            "invalid_stage_transition_{from}_to_{to}"
        )))
    }
}

/// Application decision guard. Returns the resulting status.
fn apply_decision(current: &str, decision: &str) -> Result<&'static str, ApiError> {
    match (current, decision) {
        ("submitted", "offer") | ("under_review", "offer") => Ok("offered"),
        ("offered", "accept") => Ok("accepted"),
        ("submitted", "reject") | ("under_review", "reject") | ("offered", "reject") => {
            Ok("rejected")
        }
        ("submitted", "withdraw")
        | ("under_review", "withdraw")
        | ("offered", "withdraw")
        | ("accepted", "withdraw") => Ok("withdrawn"),
        _ => Err(ApiError::Validation(format!(
            "invalid_decision_{decision}_for_{current}"
        ))),
    }
}

/// SIS status guard. `tc_issued` is terminal and may only be entered via the
/// TC endpoint (which creates the certificate atomically).
fn check_profile_transition(from: &str, to: &str) -> Result<(), ApiError> {
    if from == to {
        return Ok(());
    }
    if to == "tc_issued" {
        return Err(ApiError::Validation("use_tc_endpoint_for_tc_issued".into()));
    }
    let allowed = matches!(
        (from, to),
        ("active", "alumni" | "dropped") | ("dropped", "active") | ("alumni", "active")
    );
    if allowed {
        Ok(())
    } else {
        Err(ApiError::Validation(format!(
            "invalid_status_transition_{from}_to_{to}"
        )))
    }
}

// ---------------------------------------------------------------------------
// DTOs (local to this file; row + wire shape)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AdmissionLeadDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub applicant_name: String,
    pub gender: Option<String>,
    pub dob: Option<chrono::NaiveDate>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub source: String,
    pub program_id: Option<Uuid>,
    pub academic_year_id: Uuid,
    pub stage: String,
    pub counsellor_id: Option<Uuid>,
    pub notes: Option<String>,
    pub next_followup_on: Option<chrono::NaiveDate>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const LEAD_COLS: &str = "id, tenant_id, applicant_name, gender, dob, phone, email,
    source, program_id, academic_year_id, stage, counsellor_id, notes,
    next_followup_on, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LeadFollowupDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub lead_id: Uuid,
    pub author_id: Uuid,
    pub channel: String,
    pub note: String,
    pub next_followup_on: Option<chrono::NaiveDate>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const FOLLOWUP_COLS: &str = "id, tenant_id, lead_id, author_id, channel, note,
    next_followup_on, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ApplicationDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub lead_id: Option<Uuid>,
    pub application_no: String,
    pub applicant_name: String,
    pub dob: Option<chrono::NaiveDate>,
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub batch_id: Option<Uuid>,
    pub status: String,
    pub form_data: serde_json::Value,
    pub documents: serde_json::Value,
    pub applied_at: chrono::DateTime<chrono::Utc>,
    pub decided_at: Option<chrono::DateTime<chrono::Utc>>,
    pub decided_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const APPLICATION_COLS: &str = "id, tenant_id, lead_id, application_no, applicant_name,
    dob, program_id, academic_year_id, batch_id, status, form_data, documents,
    applied_at, decided_at, decided_by, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StudentDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub admission_no: String,
    pub roll_no: Option<String>,
    pub batch_id: Option<Uuid>,
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub admission_date: chrono::NaiveDate,
    pub category: Option<String>,
    pub blood_group: Option<String>,
    pub guardian: serde_json::Value,
    pub address: serde_json::Value,
    pub previous_school: Option<String>,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub user_display_name: Option<String>,
    pub user_email: String,
}

const STUDENT_COLS: &str = "sp.id, sp.tenant_id, sp.user_id, sp.admission_no, sp.roll_no,
    sp.batch_id, sp.program_id, sp.academic_year_id, sp.admission_date, sp.category,
    sp.blood_group, sp.guardian, sp.address, sp.previous_school, sp.status,
    sp.created_at, sp.updated_at,
    u.display_name AS user_display_name, u.email AS user_email";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StudentDocumentDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_profile_id: Uuid,
    pub doc_type: String,
    pub file_asset_id: Option<Uuid>,
    pub verified: bool,
    pub verified_by: Option<Uuid>,
    pub verified_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const DOCUMENT_COLS: &str = "id, tenant_id, student_profile_id, doc_type, file_asset_id,
    verified, verified_by, verified_at, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TcCertificateDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub student_profile_id: Uuid,
    pub tc_no: String,
    pub issued_on: chrono::NaiveDate,
    pub reason: Option<String>,
    pub last_class: Option<String>,
    pub conduct: Option<String>,
    pub dues_cleared: bool,
    pub issued_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const TC_COLS: &str = "id, tenant_id, student_profile_id, tc_no, issued_on, reason,
    last_class, conduct, dues_cleared, issued_by, created_at, updated_at";

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct CreateLead {
    pub applicant_name: String,
    pub gender: Option<String>,
    pub dob: Option<chrono::NaiveDate>,
    pub phone: Option<String>,
    pub email: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub program_id: Option<Uuid>,
    pub academic_year_id: Uuid,
    #[serde(default)]
    pub stage: Option<String>,
    pub counsellor_id: Option<Uuid>,
    pub notes: Option<String>,
    pub next_followup_on: Option<chrono::NaiveDate>,
}

#[derive(Deserialize, Default)]
pub struct PatchLead {
    pub stage: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub notes: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub next_followup_on: Option<Option<chrono::NaiveDate>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub counsellor_id: Option<Option<Uuid>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub phone: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub email: Option<Option<String>>,
}

#[derive(Deserialize)]
pub struct CreateFollowup {
    #[serde(default)]
    pub channel: Option<String>,
    pub note: String,
    pub next_followup_on: Option<chrono::NaiveDate>,
}

#[derive(Deserialize)]
pub struct CreateApplication {
    pub lead_id: Option<Uuid>,
    pub application_no: Option<String>,
    pub applicant_name: String,
    pub dob: Option<chrono::NaiveDate>,
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub batch_id: Option<Uuid>,
    #[serde(default)]
    pub form_data: Option<serde_json::Value>,
    #[serde(default)]
    pub documents: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct DecideApplication {
    /// One of `offer` / `accept` / `reject` / `withdraw`.
    pub decision: String,
    pub note: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ConvertApplication {
    /// Existing account to convert. Exactly one of `user_id` / `email` is required.
    pub user_id: Option<Uuid>,
    pub email: Option<String>,
    pub admission_no: Option<String>,
    pub roll_no: Option<String>,
    pub batch_id: Option<Uuid>,
    pub program_id: Option<Uuid>,
    pub academic_year_id: Option<Uuid>,
    pub admission_date: Option<chrono::NaiveDate>,
    pub category: Option<String>,
    pub blood_group: Option<String>,
    pub guardian: Option<serde_json::Value>,
    pub address: Option<serde_json::Value>,
    pub previous_school: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateStudent {
    pub user_id: Uuid,
    pub admission_no: Option<String>,
    pub roll_no: Option<String>,
    pub batch_id: Option<Uuid>,
    pub program_id: Uuid,
    pub academic_year_id: Uuid,
    pub admission_date: Option<chrono::NaiveDate>,
    pub category: Option<String>,
    pub blood_group: Option<String>,
    #[serde(default)]
    pub guardian: Option<serde_json::Value>,
    #[serde(default)]
    pub address: Option<serde_json::Value>,
    pub previous_school: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PatchStudent {
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub roll_no: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub batch_id: Option<Option<Uuid>>,
    pub program_id: Option<Uuid>,
    pub academic_year_id: Option<Uuid>,
    pub admission_date: Option<chrono::NaiveDate>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub category: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub blood_group: Option<Option<String>>,
    pub guardian: Option<serde_json::Value>,
    pub address: Option<serde_json::Value>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub previous_school: Option<Option<String>>,
    pub status: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateDocument {
    pub doc_type: String,
    pub file_asset_id: Option<Uuid>,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Deserialize)]
pub struct IssueTc {
    pub tc_no: Option<String>,
    pub reason: Option<String>,
    pub last_class: Option<String>,
    pub conduct: Option<String>,
    pub dues_cleared: bool,
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/admission-leads",
            routing::post(create_lead).get(list_leads),
        )
        .route("/v1/admission-leads/{id}", routing::patch(patch_lead))
        .route(
            "/v1/admission-leads/{id}/followups",
            routing::post(create_followup).get(list_followups),
        )
        .route(
            "/v1/applications",
            routing::post(create_application).get(list_applications),
        )
        .route(
            "/v1/applications/{id}/decision",
            routing::post(decide_application),
        )
        .route(
            "/v1/applications/{id}/convert",
            routing::post(convert_application),
        )
        .route(
            "/v1/students",
            routing::post(create_student).get(list_students),
        )
        .route(
            "/v1/students/{id}",
            routing::get(get_student).patch(patch_student),
        )
        .route(
            "/v1/students/{id}/documents",
            routing::post(add_document).get(list_documents),
        )
        .route("/v1/students/{id}/tc", routing::post(issue_tc))
}

// ---------------------------------------------------------------------------
// Admission leads
// ---------------------------------------------------------------------------

async fn fetch_lead(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<AdmissionLeadDto>, ApiError> {
    sqlx::query_as::<_, AdmissionLeadDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAD_COLS} FROM admission_leads WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_lead(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Json(body): Json<CreateLead>,
) -> Result<Json<AdmissionLeadDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let applicant_name = req_name(&body.applicant_name, "applicant_name", 200)?;
    let source = req_enum(
        body.source.as_deref().unwrap_or("walkin"),
        LEAD_SOURCES,
        "source",
    )?;
    let stage = req_enum(body.stage.as_deref().unwrap_or("new"), LEAD_STAGES, "stage")?;
    let gender = opt_text(body.gender, 32, "gender")?;
    let phone = opt_text(body.phone, 32, "phone")?;
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(req_email)
        .transpose()?;
    let notes = opt_text(body.notes, 4000, "notes")?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_parent(&mut tx, tenant, "academic_years", body.academic_year_id).await?;
    if let Some(program_id) = body.program_id {
        require_parent(&mut tx, tenant, "programs", program_id).await?;
    }
    if let Some(counsellor_id) = body.counsellor_id {
        if !active_member(&mut tx, tenant, counsellor_id).await? {
            return Err(ApiError::Validation("counsellor_not_in_tenant".into()));
        }
    }
    let row = sqlx::query_as::<_, AdmissionLeadDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO admission_leads
            (tenant_id, applicant_name, gender, dob, phone, email, source,
             program_id, academic_year_id, stage, counsellor_id, notes, next_followup_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING {LEAD_COLS}"
    )))
    .bind(tenant)
    .bind(&applicant_name)
    .bind(gender)
    .bind(body.dob)
    .bind(phone)
    .bind(email)
    .bind(&source)
    .bind(body.program_id)
    .bind(body.academic_year_id)
    .bind(&stage)
    .bind(body.counsellor_id)
    .bind(notes)
    .bind(body.next_followup_on)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "admission_lead.create",
        "admission_lead",
        row.id,
        Some(serde_json::json!({ "stage": stage })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_leads(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<AdmissionLeadDto>>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    if let Some(stage) = q.stage.as_deref() {
        req_enum(stage, LEAD_STAGES, "stage")?;
    }
    let search = q.search.as_deref().map(str::trim).filter(|v| !v.is_empty());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, AdmissionLeadDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAD_COLS} FROM admission_leads
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR stage = $2)
            AND ($3::text IS NULL OR (
                    applicant_name ILIKE '%' || $3 || '%'
                 OR COALESCE(email, '') ILIKE '%' || $3 || '%'
                 OR COALESCE(phone, '') ILIKE '%' || $3 || '%'))
          ORDER BY next_followup_on ASC NULLS LAST, created_at DESC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.stage.as_deref())
    .bind(search)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn patch_lead(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchLead>,
) -> Result<Json<AdmissionLeadDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    if let Some(stage) = body.stage.as_deref() {
        req_enum(stage, LEAD_STAGES, "stage")?;
    }
    let email = body
        .email
        .as_ref()
        .map(|v| match v {
            None => Ok(None),
            Some(s) if s.trim().is_empty() => Ok(None),
            Some(s) => req_email(s).map(Some),
        })
        .transpose()?
        .flatten();
    // Distinguish "absent" from explicit null-clear for double_option fields.
    let email_set = body.email.is_some();
    let phone = opt_text(body.phone.clone().flatten(), 32, "phone")?;
    let notes = opt_text(body.notes.clone().flatten(), 4000, "notes")?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_lead(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let stage = body.stage.unwrap_or_else(|| current.stage.clone());
    check_lead_transition(&current.stage, &stage)?;
    if let Some(Some(counsellor_id)) = body.counsellor_id {
        if !active_member(&mut tx, tenant, counsellor_id).await? {
            return Err(ApiError::Validation("counsellor_not_in_tenant".into()));
        }
    }

    let row = sqlx::query_as::<_, AdmissionLeadDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE admission_leads
            SET stage = $1, notes = $2, next_followup_on = $3, counsellor_id = $4,
                phone = $5, email = $6, updated_at = now()
          WHERE id = $7 AND tenant_id = $8
          RETURNING {LEAD_COLS}"
    )))
    .bind(&stage)
    .bind(if body.notes.is_some() {
        notes
    } else {
        current.notes
    })
    .bind(body.next_followup_on.unwrap_or(current.next_followup_on))
    .bind(body.counsellor_id.unwrap_or(current.counsellor_id))
    .bind(if body.phone.is_some() {
        phone
    } else {
        current.phone
    })
    .bind(if email_set { email } else { current.email })
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "admission_lead.stage_change",
        "admission_lead",
        id,
        Some(serde_json::json!({ "from": current.stage, "to": stage })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// Lead followups
// ---------------------------------------------------------------------------

async fn create_followup(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateFollowup>,
) -> Result<Json<LeadFollowupDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let channel = req_enum(
        body.channel.as_deref().unwrap_or("call"),
        FOLLOWUP_CHANNELS,
        "channel",
    )?;
    let note = req_name(&body.note, "note", 4000)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_lead(&mut tx, tenant, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let row = sqlx::query_as::<_, LeadFollowupDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO lead_followups
            (tenant_id, lead_id, author_id, channel, note, next_followup_on)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {FOLLOWUP_COLS}"
    )))
    .bind(tenant)
    .bind(id)
    .bind(ctx.user_id)
    .bind(&channel)
    .bind(&note)
    .bind(body.next_followup_on)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    if body.next_followup_on.is_some() {
        sqlx::query(
            "UPDATE admission_leads
                SET next_followup_on = $1, updated_at = now()
              WHERE id = $2 AND tenant_id = $3",
        )
        .bind(body.next_followup_on)
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "admission_lead.followup",
        "admission_lead",
        id,
        Some(serde_json::json!({ "channel": channel })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_followups(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<LeadFollowupDto>>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_lead(&mut tx, tenant, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows = sqlx::query_as::<_, LeadFollowupDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {FOLLOWUP_COLS} FROM lead_followups
          WHERE tenant_id = $1 AND lead_id = $2
          ORDER BY created_at ASC LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Applications
// ---------------------------------------------------------------------------

async fn fetch_application(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
    for_update: bool,
) -> Result<Option<ApplicationDto>, ApiError> {
    let lock = if for_update { " FOR UPDATE" } else { "" };
    sqlx::query_as::<_, ApplicationDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {APPLICATION_COLS} FROM applications
          WHERE id = $1 AND tenant_id = $2{lock}"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_application(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Json(body): Json<CreateApplication>,
) -> Result<Json<ApplicationDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let applicant_name = req_name(&body.applicant_name, "applicant_name", 200)?;
    let application_no = body
        .application_no
        .as_deref()
        .map(|v| req_name(v, "application_no", 64))
        .transpose()?;
    let form_data = body.form_data.unwrap_or(serde_json::json!({}));
    let documents = body.documents.unwrap_or(serde_json::json!([]));
    if !form_data.is_object() {
        return Err(ApiError::Validation("form_data_must_be_object".into()));
    }
    if !documents.is_array() {
        return Err(ApiError::Validation("documents_must_be_array".into()));
    }

    let year = current_year();
    let mut last_err: Option<sqlx::Error> = None;
    for attempt in 0..5 {
        let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        if let Some(lead_id) = body.lead_id {
            if fetch_lead(&mut tx, tenant, lead_id).await?.is_none() {
                return Err(ApiError::Validation("lead_not_found".into()));
            }
        }
        require_parent(&mut tx, tenant, "programs", body.program_id).await?;
        require_parent(&mut tx, tenant, "academic_years", body.academic_year_id).await?;
        if let Some(batch_id) = body.batch_id {
            require_parent(&mut tx, tenant, "batches", batch_id).await?;
        }
        let candidate = match &application_no {
            Some(n) => n.clone(),
            None => next_series_no(&mut tx, tenant, SeriesKind::Application, year, attempt).await?,
        };
        let row = sqlx::query_as::<_, ApplicationDto>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO applications
                (tenant_id, lead_id, application_no, applicant_name, dob,
                 program_id, academic_year_id, batch_id, form_data, documents)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING {APPLICATION_COLS}"
        )))
        .bind(tenant)
        .bind(body.lead_id)
        .bind(&candidate)
        .bind(&applicant_name)
        .bind(body.dob)
        .bind(body.program_id)
        .bind(body.academic_year_id)
        .bind(body.batch_id)
        .bind(&form_data)
        .bind(&documents)
        .fetch_one(&mut *tx)
        .await;
        let row = match row {
            Ok(row) => row,
            Err(e) if is_unique_violation(&e) && application_no.is_none() => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(integrity_err(e, false)),
        };
        // A fresh application advances its lead into the pipeline when the
        // lead is still in an early stage.
        if let Some(lead_id) = body.lead_id {
            let updated = sqlx::query(
                "UPDATE admission_leads SET stage = 'applied', updated_at = now()
                  WHERE id = $1 AND tenant_id = $2
                    AND stage IN ('new', 'contacted', 'counselled')",
            )
            .bind(lead_id)
            .bind(tenant)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            let _ = updated;
        }
        audit(
            &mut tx,
            tenant,
            ctx.user_id,
            "application.create",
            "application",
            row.id,
            Some(serde_json::json!({ "application_no": candidate })),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        return Ok(Json(row));
    }
    Err(internal(format!(
        "could not allocate application_no after 5 retries: {:?}",
        last_err.map(|e| e.to_string())
    )))
}

async fn list_applications(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<ApplicationDto>>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    if let Some(status) = q.status.as_deref() {
        req_enum(status, APPLICATION_STATUSES, "status")?;
    }
    let search = q.search.as_deref().map(str::trim).filter(|v| !v.is_empty());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, ApplicationDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {APPLICATION_COLS} FROM applications
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR status = $2)
            AND ($3::text IS NULL OR (
                    applicant_name ILIKE '%' || $3 || '%'
                 OR application_no ILIKE '%' || $3 || '%'))
          ORDER BY applied_at DESC LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.status.as_deref())
    .bind(search)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn decide_application(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<DecideApplication>,
) -> Result<Json<ApplicationDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let decision = body.decision.trim().to_lowercase();
    if !["offer", "accept", "reject", "withdraw"].contains(&decision.as_str()) {
        return Err(ApiError::Validation("invalid_decision".into()));
    }
    let note = opt_text(body.note, 2000, "note")?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_application(&mut tx, tenant, id, true)
        .await?
        .ok_or(ApiError::NotFound)?;
    let next = apply_decision(&current.status, &decision)?;
    let row = sqlx::query_as::<_, ApplicationDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE applications
            SET status = $1, decided_at = now(), decided_by = $2, updated_at = now()
          WHERE id = $3 AND tenant_id = $4
          RETURNING {APPLICATION_COLS}"
    )))
    .bind(next)
    .bind(ctx.user_id)
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    // An offer moves the linked lead forward in lockstep.
    if next == "offered" {
        if let Some(lead_id) = current.lead_id {
            sqlx::query(
                "UPDATE admission_leads SET stage = 'offered', updated_at = now()
                  WHERE id = $1 AND tenant_id = $2 AND stage = 'applied'",
            )
            .bind(lead_id)
            .bind(tenant)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "application.decision",
        "application",
        id,
        Some(serde_json::json!({ "decision": decision, "from": current.status, "to": next, "note": note })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// Application -> student conversion
// ---------------------------------------------------------------------------

/// Resolve the student account for conversion. The account must already exist
/// (created via sign-up or a member invitation) — conversion never mints
/// shadow users, so the JIT email-identity mapping stays unambiguous.
async fn resolve_student_user(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Option<Uuid>,
    email: Option<&str>,
) -> Result<Uuid, ApiError> {
    if let Some(id) = user_id {
        let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
        return exists.ok_or(ApiError::Validation("user_not_found".into()));
    }
    if let Some(raw) = email.map(str::trim).filter(|v| !v.is_empty()) {
        let clean = req_email(raw)?;
        let found: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
            .bind(&clean)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
        return found.ok_or(ApiError::Validation(
            "student_user_not_found_invite_first".into(),
        ));
    }
    Err(ApiError::Validation("user_id_or_email_required".into()))
}

async fn convert_application(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<ConvertApplication>,
) -> Result<Json<StudentDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let admission_no = body
        .admission_no
        .as_deref()
        .map(|v| req_name(v, "admission_no", 64))
        .transpose()?;
    let roll_no = opt_text(body.roll_no.clone(), 64, "roll_no")?;
    let category = opt_text(body.category.clone(), 64, "category")?;
    let blood_group = opt_text(body.blood_group.clone(), 16, "blood_group")?;
    let previous_school = opt_text(body.previous_school.clone(), 200, "previous_school")?;
    let guardian = body.guardian.clone().unwrap_or(serde_json::json!({}));
    let address = body.address.clone().unwrap_or(serde_json::json!({}));
    if !guardian.is_object() {
        return Err(ApiError::Validation("guardian_must_be_object".into()));
    }
    if !address.is_object() {
        return Err(ApiError::Validation("address_must_be_object".into()));
    }

    let year = current_year();
    let mut last_err: Option<String> = None;
    for attempt in 0..5 {
        let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        let app = fetch_application(&mut tx, tenant, id, true)
            .await?
            .ok_or(ApiError::NotFound)?;
        if app.status != "accepted" {
            return Err(ApiError::Conflict("application_not_accepted".into()));
        }
        // One application converts to exactly one student. The duplicate probe
        // below only catches a repeat for the SAME user, so without this a
        // second call with a different `user_id`/`email` would mint another
        // profile, another admission number and another seat off the same
        // application. `applications` has no `converted_*` column yet, and the
        // audit row is written in the same tx as the conversion, so it is the
        // authoritative marker; the `FOR UPDATE` on the application row above
        // serializes concurrent calls.
        let converted: Option<Uuid> = sqlx::query_scalar(
            "SELECT resource_id FROM audit_events
              WHERE tenant_id = $1 AND resource_type = 'application'
                AND resource_id = $2 AND action = 'application.convert'
              LIMIT 1",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if converted.is_some() {
            return Err(ApiError::Conflict("application_already_converted".into()));
        }
        let student_user_id =
            resolve_student_user(&mut tx, body.user_id, body.email.as_deref()).await?;
        let already: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM student_profiles WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(tenant)
        .bind(student_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if already.is_some() {
            return Err(ApiError::Conflict("already_converted".into()));
        }

        let program_id = body.program_id.unwrap_or(app.program_id);
        let academic_year_id = body.academic_year_id.unwrap_or(app.academic_year_id);
        let batch_id = body.batch_id.or(app.batch_id);
        require_parent(&mut tx, tenant, "programs", program_id).await?;
        require_parent(&mut tx, tenant, "academic_years", academic_year_id).await?;
        if let Some(batch_id) = batch_id {
            require_parent(&mut tx, tenant, "batches", batch_id).await?;
            // Lock order: batch FOR UPDATE first, then tenant seat lock
            // (check_seat_available below). Matches create_student and the
            // foundation enroll/transfer order.
            if !batch_has_space_locked(&mut tx, tenant, batch_id).await? {
                return Err(ApiError::Conflict("batch_full".into()));
            }
        }
        // Seat-cap: a conversion that activates a new membership consumes a
        // seat exactly like an invitation redemption. Already-active members
        // pass through; otherwise a blocking plan at cap gets 409.
        check_seat_available(&mut tx, tenant, student_user_id).await?;
        let candidate = match &admission_no {
            Some(n) => n.clone(),
            None => next_series_no(&mut tx, tenant, SeriesKind::Admission, year, attempt).await?,
        };

        ensure_student_membership(&mut tx, tenant, student_user_id).await?;
        let profile_id: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO student_profiles
                (tenant_id, user_id, admission_no, roll_no, batch_id, program_id,
                 academic_year_id, admission_date, category, blood_group,
                 guardian, address, previous_school)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
             RETURNING id",
        )
        .bind(tenant)
        .bind(student_user_id)
        .bind(&candidate)
        .bind(&roll_no)
        .bind(batch_id)
        .bind(program_id)
        .bind(academic_year_id)
        .bind(
            body.admission_date
                .unwrap_or_else(|| chrono::Utc::now().date_naive()),
        )
        .bind(&category)
        .bind(&blood_group)
        .bind(&guardian)
        .bind(&address)
        .bind(&previous_school)
        .fetch_one(&mut *tx)
        .await;
        let profile_id = match profile_id {
            Ok(pid) => pid,
            Err(e) if is_unique_violation(&e) && admission_no.is_none() => {
                last_err = Some(e.to_string());
                continue;
            }
            Err(e) => return Err(integrity_err(e, false)),
        };

        if let Some(batch_id) = batch_id {
            sqlx::query(
                "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
                 VALUES ($1, $2, $3, 'student', 'active')
                 ON CONFLICT (batch_id, user_id)
                 DO UPDATE SET status = 'active', role = 'student', updated_at = now()",
            )
            .bind(tenant)
            .bind(batch_id)
            .bind(student_user_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| integrity_err(e, false))?;
        }
        if let Some(lead_id) = app.lead_id {
            sqlx::query(
                "UPDATE admission_leads SET stage = 'enrolled', updated_at = now()
                  WHERE id = $1 AND tenant_id = $2 AND stage IN ('applied', 'offered')",
            )
            .bind(lead_id)
            .bind(tenant)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        audit(
            &mut tx,
            tenant,
            ctx.user_id,
            "application.convert",
            "application",
            id,
            Some(
                serde_json::json!({ "student_profile_id": profile_id, "admission_no": candidate }),
            ),
        )
        .await?;
        audit(
            &mut tx,
            tenant,
            ctx.user_id,
            "student.create",
            "student_profile",
            profile_id,
            Some(serde_json::json!({ "via_application": id })),
        )
        .await?;
        tx.commit().await.map_err(internal)?;

        let mut tx2 = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        let dto = fetch_student(&mut tx2, tenant, profile_id)
            .await?
            .ok_or(ApiError::NotFound)?;
        tx2.commit().await.map_err(internal)?;
        return Ok(Json(dto));
    }
    Err(internal(format!(
        "could not allocate admission_no after 5 retries: {last_err:?}"
    )))
}

// ---------------------------------------------------------------------------
// Students
// ---------------------------------------------------------------------------

async fn fetch_student(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<StudentDto>, ApiError> {
    sqlx::query_as::<_, StudentDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {STUDENT_COLS} FROM student_profiles sp
          JOIN users u ON u.id = sp.user_id
         WHERE sp.id = $1 AND sp.tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// P0 race fix for TC double-issue: locks the student_profile row BEFORE the
/// status / tc-exists checks and holds to commit, so a concurrent issue_tc
/// blocks here and then sees `tc_issued` / the existing certificate instead
/// of inserting a second row. `FOR UPDATE OF sp` locks only the profile row,
/// not the joined users row (shared across tenants).
async fn fetch_student_for_update(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<StudentDto>, ApiError> {
    sqlx::query_as::<_, StudentDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {STUDENT_COLS} FROM student_profiles sp
          JOIN users u ON u.id = sp.user_id
         WHERE sp.id = $1 AND sp.tenant_id = $2 FOR UPDATE OF sp"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_student(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Json(body): Json<CreateStudent>,
) -> Result<Json<StudentDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let admission_no = body
        .admission_no
        .as_deref()
        .map(|v| req_name(v, "admission_no", 64))
        .transpose()?;
    let roll_no = opt_text(body.roll_no.clone(), 64, "roll_no")?;
    let category = opt_text(body.category.clone(), 64, "category")?;
    let blood_group = opt_text(body.blood_group.clone(), 16, "blood_group")?;
    let previous_school = opt_text(body.previous_school.clone(), 200, "previous_school")?;
    let guardian = body.guardian.clone().unwrap_or(serde_json::json!({}));
    let address = body.address.clone().unwrap_or(serde_json::json!({}));
    if !guardian.is_object() {
        return Err(ApiError::Validation("guardian_must_be_object".into()));
    }
    if !address.is_object() {
        return Err(ApiError::Validation("address_must_be_object".into()));
    }

    let year = current_year();
    let mut last_err: Option<String> = None;
    for attempt in 0..5 {
        let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        if !active_member(&mut tx, tenant, body.user_id).await? {
            // Tolerate provisioned-but-never-activated accounts: the admissions
            // office may create the SIS record first; the seat is ensured below.
            let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
                .bind(body.user_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
            if exists.is_none() {
                return Err(ApiError::Validation("user_not_found".into()));
            }
        }
        require_parent(&mut tx, tenant, "programs", body.program_id).await?;
        require_parent(&mut tx, tenant, "academic_years", body.academic_year_id).await?;
        if let Some(batch_id) = body.batch_id {
            require_parent(&mut tx, tenant, "batches", batch_id).await?;
            // Lock order: batch FOR UPDATE first, then tenant seat lock
            // (check_seat_available below). Matches convert_application.
            if !batch_has_space_locked(&mut tx, tenant, batch_id).await? {
                return Err(ApiError::Conflict("batch_full".into()));
            }
        }
        // Seat-cap: direct SIS creates consume a seat like invitation
        // redemptions. Already-active members pass through; otherwise a
        // blocking plan at cap gets 409 `seat_limit_reached`.
        check_seat_available(&mut tx, tenant, body.user_id).await?;
        let candidate = match &admission_no {
            Some(n) => n.clone(),
            None => next_series_no(&mut tx, tenant, SeriesKind::Admission, year, attempt).await?,
        };
        ensure_student_membership(&mut tx, tenant, body.user_id).await?;
        let profile_id: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO student_profiles
                (tenant_id, user_id, admission_no, roll_no, batch_id, program_id,
                 academic_year_id, admission_date, category, blood_group,
                 guardian, address, previous_school)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
             RETURNING id",
        )
        .bind(tenant)
        .bind(body.user_id)
        .bind(&candidate)
        .bind(&roll_no)
        .bind(body.batch_id)
        .bind(body.program_id)
        .bind(body.academic_year_id)
        .bind(
            body.admission_date
                .unwrap_or_else(|| chrono::Utc::now().date_naive()),
        )
        .bind(&category)
        .bind(&blood_group)
        .bind(&guardian)
        .bind(&address)
        .bind(&previous_school)
        .fetch_one(&mut *tx)
        .await;
        let profile_id = match profile_id {
            Ok(pid) => pid,
            Err(e) if is_unique_violation(&e) && admission_no.is_none() => {
                last_err = Some(e.to_string());
                continue;
            }
            Err(e) => return Err(integrity_err(e, false)),
        };
        if let Some(batch_id) = body.batch_id {
            sqlx::query(
                "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
                 VALUES ($1, $2, $3, 'student', 'active')
                 ON CONFLICT (batch_id, user_id)
                 DO UPDATE SET status = 'active', role = 'student', updated_at = now()",
            )
            .bind(tenant)
            .bind(batch_id)
            .bind(body.user_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| integrity_err(e, false))?;
        }
        audit(
            &mut tx,
            tenant,
            ctx.user_id,
            "student.create",
            "student_profile",
            profile_id,
            Some(serde_json::json!({ "admission_no": candidate })),
        )
        .await?;
        tx.commit().await.map_err(internal)?;

        let mut tx2 = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        let dto = fetch_student(&mut tx2, tenant, profile_id)
            .await?
            .ok_or(ApiError::NotFound)?;
        tx2.commit().await.map_err(internal)?;
        return Ok(Json(dto));
    }
    Err(internal(format!(
        "could not allocate admission_no after 5 retries: {last_err:?}"
    )))
}

async fn list_students(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<StudentDto>>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    if let Some(status) = q.status.as_deref() {
        req_enum(status, PROFILE_STATUSES, "status")?;
    }
    let search = q.search.as_deref().map(str::trim).filter(|v| !v.is_empty());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, StudentDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {STUDENT_COLS} FROM student_profiles sp
          JOIN users u ON u.id = sp.user_id
         WHERE sp.tenant_id = $1
           AND ($2::text IS NULL OR sp.status = $2)
           AND ($3::text IS NULL OR (
                   sp.admission_no ILIKE '%' || $3 || '%'
                OR COALESCE(sp.roll_no, '') ILIKE '%' || $3 || '%'
                OR COALESCE(u.display_name, '') ILIKE '%' || $3 || '%'
                OR u.email ILIKE '%' || $3 || '%'))
         ORDER BY sp.admission_no ASC LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.status.as_deref())
    .bind(search)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_student(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<StudentDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = fetch_student(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_student(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchStudent>,
) -> Result<Json<StudentDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    if let Some(status) = body.status.as_deref() {
        req_enum(status, PROFILE_STATUSES, "status")?;
    }
    let roll_no = opt_text(body.roll_no.clone().flatten(), 64, "roll_no")?;
    let category = opt_text(body.category.clone().flatten(), 64, "category")?;
    let blood_group = opt_text(body.blood_group.clone().flatten(), 16, "blood_group")?;
    let previous_school = opt_text(
        body.previous_school.clone().flatten(),
        200,
        "previous_school",
    )?;
    if let Some(g) = body.guardian.as_ref() {
        if !g.is_object() {
            return Err(ApiError::Validation("guardian_must_be_object".into()));
        }
    }
    if let Some(a) = body.address.as_ref() {
        if !a.is_object() {
            return Err(ApiError::Validation("address_must_be_object".into()));
        }
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_student(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let status = body.status.clone().unwrap_or(current.status.clone());
    check_profile_transition(&current.status, &status)?;
    let program_id = body.program_id.unwrap_or(current.program_id);
    let academic_year_id = body.academic_year_id.unwrap_or(current.academic_year_id);
    if program_id != current.program_id {
        require_parent(&mut tx, tenant, "programs", program_id).await?;
    }
    if academic_year_id != current.academic_year_id {
        require_parent(&mut tx, tenant, "academic_years", academic_year_id).await?;
    }
    let batch_id = body.batch_id.unwrap_or(current.batch_id);
    // Roster maintenance. `batch_enrollments` has to follow BOTH the profile's
    // batch and its status, otherwise a student un-assigned with
    // `{"batch_id": null}` or marked `alumni`/`dropped` keeps an `active`
    // roster row and goes on consuming the batch's capacity.
    let departed = matches!(status.as_str(), "alumni" | "dropped");
    if batch_id != current.batch_id || status != current.status {
        match batch_id.filter(|_| !departed) {
            Some(target) => {
                require_parent(&mut tx, tenant, "batches", target).await?;
                // Batch row locked here and held to commit so the space check
                // cannot race a concurrent convert/create/patch.
                if !batch_has_space_locked(&mut tx, tenant, target).await? {
                    return Err(ApiError::Conflict("batch_full".into()));
                }
                // Move the roster row: prior active batch enrollments for this
                // user flip to `transferred`, the new batch becomes `active`.
                sqlx::query(
                    "UPDATE batch_enrollments SET status = 'transferred', updated_at = now()
                      WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'
                        AND batch_id <> $3",
                )
                .bind(tenant)
                .bind(current.user_id)
                .bind(target)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                sqlx::query(
                    "INSERT INTO batch_enrollments (tenant_id, batch_id, user_id, role, status)
                     VALUES ($1, $2, $3, 'student', 'active')
                     ON CONFLICT (batch_id, user_id)
                     DO UPDATE SET status = 'active', role = 'student', updated_at = now()",
                )
                .bind(tenant)
                .bind(target)
                .bind(current.user_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| integrity_err(e, false))?;
            }
            None => {
                let exit = roster_exit_status(&status);
                release_active_enrollments(&mut tx, tenant, current.user_id, exit).await?;
            }
        }
    }

    sqlx::query(
        "UPDATE student_profiles
            SET roll_no = $1, batch_id = $2, program_id = $3, academic_year_id = $4,
                admission_date = $5, category = $6, blood_group = $7, guardian = $8,
                address = $9, previous_school = $10, status = $11, updated_at = now()
          WHERE id = $12 AND tenant_id = $13",
    )
    .bind(if body.roll_no.is_some() {
        roll_no
    } else {
        current.roll_no.clone()
    })
    .bind(batch_id)
    .bind(program_id)
    .bind(academic_year_id)
    .bind(body.admission_date.unwrap_or(current.admission_date))
    .bind(if body.category.is_some() {
        category
    } else {
        current.category.clone()
    })
    .bind(if body.blood_group.is_some() {
        blood_group
    } else {
        current.blood_group.clone()
    })
    .bind(body.guardian.clone().unwrap_or(current.guardian.clone()))
    .bind(body.address.clone().unwrap_or(current.address.clone()))
    .bind(if body.previous_school.is_some() {
        previous_school
    } else {
        current.previous_school.clone()
    })
    .bind(&status)
    .bind(id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "student.update",
        "student_profile",
        id,
        Some(serde_json::json!({ "from_status": current.status, "to_status": status })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let mut tx2 = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let dto = fetch_student(&mut tx2, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx2.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

// ---------------------------------------------------------------------------
// Student documents
// ---------------------------------------------------------------------------

async fn add_document(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateDocument>,
) -> Result<Json<StudentDocumentDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let doc_type = req_name(&body.doc_type, "doc_type", 100)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_student(&mut tx, tenant, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    if let Some(asset_id) = body.file_asset_id {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM file_assets WHERE id = $1 AND tenant_id = $2")
                .bind(asset_id)
                .bind(tenant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        if exists.is_none() {
            return Err(ApiError::Validation("file_asset_not_found".into()));
        }
    }
    let (verified_by, verified_at): (Option<Uuid>, Option<chrono::DateTime<chrono::Utc>>) =
        if body.verified {
            (Some(ctx.user_id), Some(chrono::Utc::now()))
        } else {
            (None, None)
        };
    let row = sqlx::query_as::<_, StudentDocumentDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO student_documents
            (tenant_id, student_profile_id, doc_type, file_asset_id,
             verified, verified_by, verified_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING {DOCUMENT_COLS}"
    )))
    .bind(tenant)
    .bind(id)
    .bind(&doc_type)
    .bind(body.file_asset_id)
    .bind(body.verified)
    .bind(verified_by)
    .bind(verified_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    audit(
        &mut tx,
        tenant,
        ctx.user_id,
        "student.document_add",
        "student_profile",
        id,
        Some(serde_json::json!({ "doc_type": doc_type, "verified": body.verified })),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_documents(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<StudentDocumentDto>>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    if fetch_student(&mut tx, tenant, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows = sqlx::query_as::<_, StudentDocumentDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DOCUMENT_COLS} FROM student_documents
          WHERE tenant_id = $1 AND student_profile_id = $2
          ORDER BY created_at ASC LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Transfer certificates
// ---------------------------------------------------------------------------

async fn issue_tc(
    State(s): State<AppState>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<IssueTc>,
) -> Result<Json<TcCertificateDto>, ApiError> {
    require_admissions(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    if !body.dues_cleared {
        return Err(ApiError::Conflict("dues_not_cleared".into()));
    }
    let tc_no = body
        .tc_no
        .as_deref()
        .map(|v| req_name(v, "tc_no", 64))
        .transpose()?;
    let reason = opt_text(body.reason.clone(), 2000, "reason")?;
    let last_class = opt_text(body.last_class.clone(), 64, "last_class")?;
    let conduct = opt_text(body.conduct.clone(), 64, "conduct")?;

    let year = current_year();
    let mut last_err: Option<String> = None;
    for attempt in 0..5 {
        let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
            .await
            .map_err(internal)?;
        let profile = fetch_student_for_update(&mut tx, tenant, id)
            .await?
            .ok_or(ApiError::NotFound)?;
        if profile.status == "tc_issued" {
            return Err(ApiError::Conflict("tc_already_issued".into()));
        }
        if profile.status != "active" {
            return Err(ApiError::Conflict("tc_requires_active_student".into()));
        }
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM tc_certificates WHERE tenant_id = $1 AND student_profile_id = $2",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if existing.is_some() {
            return Err(ApiError::Conflict("tc_already_issued".into()));
        }
        let candidate = match &tc_no {
            Some(n) => n.clone(),
            None => next_series_no(&mut tx, tenant, SeriesKind::Tc, year, attempt).await?,
        };
        let row = sqlx::query_as::<_, TcCertificateDto>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO tc_certificates
                (tenant_id, student_profile_id, tc_no, reason, last_class,
                 conduct, dues_cleared, issued_by)
             VALUES ($1, $2, $3, $4, $5, $6, true, $7)
             RETURNING {TC_COLS}"
        )))
        .bind(tenant)
        .bind(id)
        .bind(&candidate)
        .bind(&reason)
        .bind(&last_class)
        .bind(&conduct)
        .bind(ctx.user_id)
        .fetch_one(&mut *tx)
        .await;
        let row = match row {
            Ok(row) => row,
            Err(e) if is_tc_profile_duplicate(&e) => {
                return Err(ApiError::Conflict("tc_already_issued".into()));
            }
            Err(e) if is_unique_violation(&e) && tc_no.is_none() => {
                last_err = Some(e.to_string());
                continue;
            }
            Err(e) => return Err(integrity_err(e, false)),
        };
        sqlx::query(
            "UPDATE student_profiles SET status = 'tc_issued', updated_at = now()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        // A student who has been issued a TC has left: free the batch seat,
        // otherwise the roster row stays `active` forever and the batch can
        // never be refilled.
        let exit = roster_exit_status("tc_issued");
        release_active_enrollments(&mut tx, tenant, profile.user_id, exit).await?;
        audit(
            &mut tx,
            tenant,
            ctx.user_id,
            "student.tc_issue",
            "student_profile",
            id,
            Some(serde_json::json!({ "tc_no": candidate })),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        return Ok(Json(row));
    }
    Err(internal(format!(
        "could not allocate tc_no after 5 retries: {last_err:?}"
    )))
}

#[cfg(test)]
mod tests {
    use super::{check_profile_transition, roster_exit_status};

    /// Every value returned here must satisfy the `batch_enrollments.status`
    /// CHECK in `migrations/20260911000001_erp_foundation.sql`.
    const ENROLLMENT_STATUSES: &[&str] = &["active", "completed", "dropped", "transferred"];

    #[test]
    fn roster_exit_status_stays_within_the_enrollment_check() {
        for profile_status in ["active", "alumni", "tc_issued", "dropped"] {
            let exit = roster_exit_status(profile_status);
            assert!(
                ENROLLMENT_STATUSES.contains(&exit),
                "{profile_status} mapped to unsupported enrollment status {exit}"
            );
            assert_ne!(exit, "active", "{profile_status} must free the batch seat");
        }
    }

    #[test]
    fn roster_exit_status_maps_each_departure_reason() {
        assert_eq!(roster_exit_status("alumni"), "completed");
        assert_eq!(roster_exit_status("dropped"), "dropped");
        assert_eq!(roster_exit_status("tc_issued"), "transferred");
        // A still-active student simply un-assigned from their batch.
        assert_eq!(roster_exit_status("active"), "transferred");
    }

    #[test]
    fn departing_statuses_are_reachable_from_active() {
        assert!(check_profile_transition("active", "alumni").is_ok());
        assert!(check_profile_transition("active", "dropped").is_ok());
        assert!(check_profile_transition("active", "tc_issued").is_err());
    }
}
