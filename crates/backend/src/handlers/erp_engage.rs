// crates/backend/src/handlers/erp_engage.rs
//
// Phase D: WhatsApp engagement + fee dunning + finance/governance surfaces.
//
//   * WhatsApp templates / outbox / per-user prefs (mock WA sender)
//   * Fee dunning rules + dunning runs (overdue invoice scan -> wa_outbox)
//   * Finance period locks per academic year
//   * Consent registry (photos / biometric / gps / ai ...)
//   * Saved BI dashboards (jsonb passthrough)
//   * Vendor DPAs + UDISE export
//
// Routes (all under the authed router):
//   * GET    /v1/engage/templates               (OrgManage | BillingManage)
//   * POST   /v1/engage/templates
//   * GET    /v1/engage/templates/{id}
//   * PATCH  /v1/engage/templates/{id}
//   * DELETE /v1/engage/templates/{id}
//   * POST   /v1/engage/send                    (Teach | MembersManage)
//   * GET    /v1/engage/prefs                   (own row)
//   * POST   /v1/engage/prefs                   (upsert own)
//   * GET    /v1/engage/prefs/admin             (MembersManage listing)
//   * GET    /v1/engage/dunning-rules           (OrgManage | BillingManage)
//   * POST   /v1/engage/dunning-rules
//   * GET    /v1/engage/dunning-rules/{id}
//   * PATCH  /v1/engage/dunning-rules/{id}
//   * DELETE /v1/engage/dunning-rules/{id}
//   * POST   /v1/engage/dunning/run             (scan overdue invoices)
//   * GET    /v1/engage/dunning/runs            (run history)
//   * GET    /v1/gov/period-locks               (OrgManage | BillingManage)
//   * POST   /v1/gov/period-locks               (upsert per academic year)
//   * POST   /v1/gov/period-locks/{id}/lock     (BillingManage)
//   * POST   /v1/gov/period-locks/{id}/unlock   (BillingManage)
//   * GET    /v1/gov/consents                   (own; ?user_id = staff view)
//   * POST   /v1/gov/consents                   (upsert own / staff on behalf)
//   * GET    /v1/bi/dashboards                  (OrgManage | Teach read)
//   * POST   /v1/bi/dashboards                  (OrgManage)
//   * GET    /v1/bi/dashboards/{id}
//   * PATCH  /v1/bi/dashboards/{id}             (OrgManage)
//   * DELETE /v1/bi/dashboards/{id}             (OrgManage)
//   * GET    /v1/gov/vendor-dpas                (OrgManage)
//   * POST   /v1/gov/vendor-dpas
//   * GET    /v1/gov/vendor-dpas/{id}
//   * PATCH  /v1/gov/vendor-dpas/{id}
//   * DELETE /v1/gov/vendor-dpas/{id}
//   * GET    /v1/gov/udise/export               (OrgManage)
//
// WIRING (returned as a snippet, NOT applied — mod.rs / lib.rs untouched):
//   // crates/backend/src/handlers/mod.rs
//   pub mod erp_engage;
//   // crates/backend/src/lib.rs, inside the authed router builder:
//   .merge(handlers::erp_engage::routes())
//
// Same defences as the earlier ERP phases: every read/write runs inside
// `db::begin_with_context` (sets the RLS GUCs) AND filters on tenant_id
// explicitly (defence-in-depth), pagination is clamped, and all SQL goes
// through runtime sqlx with `AssertSqlSafe` (no compile-time macros — there
// is no DATABASE_URL at build). The only interpolated fragments are the
// closed-set column constants below; never user input.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::BigDecimal;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/engage/templates",
            routing::get(list_templates).post(create_template),
        )
        .route(
            "/v1/engage/templates/{id}",
            routing::get(get_template)
                .patch(patch_template)
                .delete(delete_template),
        )
        .route("/v1/engage/send", routing::post(send_wa))
        .route(
            "/v1/engage/prefs",
            routing::get(get_own_prefs).post(upsert_own_prefs),
        )
        .route("/v1/engage/prefs/admin", routing::get(list_prefs_admin))
        .route(
            "/v1/engage/dunning-rules",
            routing::get(list_dunning_rules).post(create_dunning_rule),
        )
        .route(
            "/v1/engage/dunning-rules/{id}",
            routing::get(get_dunning_rule)
                .patch(patch_dunning_rule)
                .delete(delete_dunning_rule),
        )
        .route("/v1/engage/dunning/run", routing::post(run_dunning))
        .route("/v1/engage/dunning/runs", routing::get(list_dunning_runs))
        .route(
            "/v1/gov/period-locks",
            routing::get(list_period_locks).post(upsert_period_lock),
        )
        .route("/v1/gov/period-locks/{id}/lock", routing::post(lock_period))
        .route(
            "/v1/gov/period-locks/{id}/unlock",
            routing::post(unlock_period),
        )
        .route(
            "/v1/gov/consents",
            routing::get(list_consents).post(upsert_consent),
        )
        .route(
            "/v1/bi/dashboards",
            routing::get(list_dashboards).post(create_dashboard),
        )
        .route(
            "/v1/bi/dashboards/{id}",
            routing::get(get_dashboard)
                .patch(patch_dashboard)
                .delete(delete_dashboard),
        )
        .route(
            "/v1/gov/vendor-dpas",
            routing::get(list_vendor_dpas).post(create_vendor_dpa),
        )
        .route(
            "/v1/gov/vendor-dpas/{id}",
            routing::get(get_vendor_dpa)
                .patch(patch_vendor_dpa)
                .delete(delete_vendor_dpa),
        )
        .route("/v1/gov/udise/export", routing::get(udise_export))
}

// ---------------------------------------------------------------------------
// Auth gates + shared helpers
// ---------------------------------------------------------------------------

/// Finance/ops gate: BillingManage OR OrganizationManage (templates, dunning
/// rules, period locks, dunning runs, BI writes, UDISE, vendor DPAs).
fn require_org_or_billing(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    if !(ctx.can_manage_billing() || ctx.can_manage_organization()) {
        return Err(ApiError::Forbidden);
    }
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Send gate: Teach OR MembersManage (teachers send attendance/result pings;
/// the office sends fee reminders).
fn require_sender(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    if !(ctx.can_teach() || ctx.can_manage_members()) {
        return Err(ApiError::Forbidden);
    }
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Any tenant member (own prefs / own consents).
fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
        offset.unwrap_or(0).max(0),
    )
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn req_text(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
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

fn req_enum(value: &str, allowed: &[&str], field: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if allowed.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!("{field}_invalid")))
    }
}

fn opt_enum(
    value: Option<&str>,
    allowed: &[&str],
    field: &str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(v) => req_enum(v, allowed, field).map(Some),
    }
}

/// Map Postgres integrity errors to stable API errors.
fn integrity_err(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict("already_exists".into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            // CHECK violation (e.g. expires_on < signed_on).
            Some("23514") => return ApiError::Validation("check_violation".into()),
            _ => {}
        }
    }
    internal(e)
}

/// Tenant-scoped existence probe for parent tables. Table names come from a
/// closed call-site set, never from user input.
async fn require_parent(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    table: &'static str,
    id: Uuid,
) -> Result<(), ApiError> {
    debug_assert!(matches!(table, "academic_years"));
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

/// Highest positional `{{N}}` marker in a WhatsApp template body — the number
/// of params a send must supply. `{{1}}` may repeat; only the highest index
/// counts, matching the WhatsApp HSM convention.
fn template_var_count(body: &str) -> usize {
    let mut max = 0usize;
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let Some(end_rel) = rest[start + 2..].find("}}") else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + end_rel];
        if let Ok(n) = inner.trim().parse::<usize>() {
            max = max.max(n);
        }
        rest = &rest[start + 2 + end_rel + 2..];
    }
    max
}

// ---------------------------------------------------------------------------
// WhatsApp templates
// ---------------------------------------------------------------------------

const TPL_CATEGORIES: &[&str] = &["fee", "attendance", "result", "admission"];
const TPL_STATUSES: &[&str] = &["draft", "active", "archived"];

const TPL_COLS: &str = "id, name, lang, category, body_text, status, created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct WaTemplateDto {
    pub id: Uuid,
    pub name: String,
    pub lang: String,
    pub category: String,
    pub body_text: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize, Default)]
struct TemplateListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct CreateTemplate {
    pub name: String,
    #[serde(default)]
    pub lang: Option<String>,
    pub category: String,
    pub body_text: String,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Deserialize)]
struct PatchTemplate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub body_text: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

async fn list_templates(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<TemplateListQuery>,
) -> Result<Json<Vec<WaTemplateDto>>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    if let Some(c) = q.category.as_deref() {
        req_enum(c, TPL_CATEGORIES, "category")?;
    }
    if let Some(st) = q.status.as_deref() {
        req_enum(st, TPL_STATUSES, "status")?;
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, WaTemplateDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {TPL_COLS} FROM wa_templates
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR category = $2)
            AND ($3::text IS NULL OR status = $3)
          ORDER BY created_at DESC, id DESC
          LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(q.category.as_deref())
    .bind(q.status.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_template(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<WaTemplateDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, WaTemplateDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {TPL_COLS} FROM wa_templates WHERE id = $1 AND tenant_id = $2"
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

async fn create_template(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateTemplate>,
) -> Result<Json<WaTemplateDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = req_text(&body.name, "name", 128)?;
    let lang = body
        .lang
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("en")
        .to_string();
    if lang.chars().count() > 16 {
        return Err(ApiError::Validation("lang_too_long".into()));
    }
    let category = req_enum(&body.category, TPL_CATEGORIES, "category")?;
    let body_text = req_text(&body.body_text, "body_text", 4000)?;
    let status = body
        .status
        .as_deref()
        .map(|v| req_enum(v, TPL_STATUSES, "status"))
        .transpose()?
        .unwrap_or_else(|| "active".to_string());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, WaTemplateDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO wa_templates (tenant_id, name, lang, category, body_text, status)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {TPL_COLS}"
    )))
    .bind(tenant)
    .bind(&name)
    .bind(&lang)
    .bind(&category)
    .bind(&body_text)
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_template(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchTemplate>,
) -> Result<Json<WaTemplateDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|v| req_text(v, "name", 128))
        .transpose()?;
    let lang = opt_text(body.lang, 16, "lang")?;
    let category = opt_enum(body.category.as_deref(), TPL_CATEGORIES, "category")?;
    let body_text = opt_text(body.body_text, 4000, "body_text")?;
    let status = opt_enum(body.status.as_deref(), TPL_STATUSES, "status")?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, WaTemplateDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE wa_templates SET
            name = COALESCE($3, name),
            lang = COALESCE($4, lang),
            category = COALESCE($5, category),
            body_text = COALESCE($6, body_text),
            status = COALESCE($7, status),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {TPL_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(lang)
    .bind(category)
    .bind(body_text)
    .bind(status)
    .fetch_optional(&mut *tx)
    .await
    .map_err(integrity_err)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_template(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Outbox rows intentionally survive (FK-less template NAME send log).
    let res = sqlx::query("DELETE FROM wa_templates WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// WhatsApp send (mock provider)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SendWa {
    /// E.164-ish destination, e.g. "+919876543210".
    pub to: String,
    /// wa_templates NAME (unique per tenant).
    pub template: String,
    /// Positional template params — must match the template's {{N}} count.
    #[serde(default)]
    pub params: Vec<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct WaOutboxDto {
    pub id: Uuid,
    pub to_phone: String,
    pub template: String,
    pub params: Value,
    pub event_kind: String,
    pub related_id: Option<Uuid>,
    pub status: String,
    pub provider_msg_id: Option<String>,
    pub scheduled_at: chrono::DateTime<chrono::Utc>,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const OUTBOX_COLS: &str = "id, to_phone, template, params, event_kind, related_id, status,
    provider_msg_id, scheduled_at, sent_at, created_at, updated_at";

/// Loose E.164 shape guard: a leading `+` then 8-15 digits. Not a full phone
/// validator — just enough that junk cannot enter the immutable send log.
fn valid_e164(v: &str) -> bool {
    let Some(digits) = v.strip_prefix('+') else {
        return false;
    };
    let len = digits.len();
    (8..=15).contains(&len) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Validate a template + params pair, queue an outbox row, then run the MOCK
/// provider which immediately flips the row to `sent`. The outbox is the
/// immutable send log; a real integration later swaps the mock UPDATE for a
/// provider call + webhook status transitions (delivered/read/failed).
async fn send_wa(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SendWa>,
) -> Result<Json<WaOutboxDto>, ApiError> {
    let tenant = require_sender(&ctx)?;
    let to = req_text(&body.to, "to", 32)?;
    if !valid_e164(&to) {
        return Err(ApiError::Validation("to_invalid_e164".into()));
    }
    let template_name = req_text(&body.template, "template", 128)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let tpl: Option<(String, String)> = sqlx::query_as(
        "SELECT body_text, status FROM wa_templates
          WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tenant)
    .bind(&template_name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some((tpl_body, tpl_status)) = tpl else {
        return Err(ApiError::Validation("template_not_found".into()));
    };
    // Only `active` templates may be sent: a draft is still being written and
    // an archived one is retired.
    if tpl_status != "active" {
        return Err(ApiError::Validation("template_not_active".into()));
    }
    let expected = template_var_count(&tpl_body);
    if body.params.len() != expected {
        return Err(ApiError::Validation(format!(
            "params_count_mismatch: expected {expected}, got {}",
            body.params.len()
        )));
    }
    let params = serde_json::to_value(&body.params).map_err(internal)?;

    // Best-effort opt-out honouring: `to` is a bare phone string, so the only
    // link back to a user is a reverse lookup through the guardian record. A
    // number that matches no guardian cannot be checked and is allowed.
    let opted_out: bool = sqlx::query_scalar(
        "SELECT COALESCE(bool_or(wp.opted_out), FALSE)
           FROM student_profiles sp
           LEFT JOIN wa_prefs wp
                  ON wp.tenant_id = sp.tenant_id AND wp.user_id = sp.user_id
          WHERE sp.tenant_id = $1
            AND (sp.guardian->>'phone' = $2
                 OR sp.guardian->>'mobile' = $2
                 OR sp.guardian->>'whatsapp' = $2)",
    )
    .bind(tenant)
    .bind(&to)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if opted_out {
        return Err(ApiError::Validation("recipient_opted_out".into()));
    }

    let queued: WaOutboxDto = sqlx::query_as::<_, WaOutboxDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO wa_outbox (tenant_id, to_phone, template, params, event_kind)
         VALUES ($1, $2, $3, $4, 'manual')
         RETURNING {OUTBOX_COLS}"
    )))
    .bind(tenant)
    .bind(&to)
    .bind(&template_name)
    .bind(&params)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    // Mock sender: mark sent immediately with a synthetic provider id.
    let provider_msg_id = format!("mock-{}", Uuid::new_v4().simple());
    let sent: WaOutboxDto = sqlx::query_as::<_, WaOutboxDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE wa_outbox SET status = 'sent', provider_msg_id = $3,
                sent_at = now(), updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {OUTBOX_COLS}"
    )))
    .bind(queued.id)
    .bind(tenant)
    .bind(&provider_msg_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(sent))
}

// ---------------------------------------------------------------------------
// WhatsApp prefs
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct WaPrefsDto {
    pub id: Uuid,
    pub user_id: Uuid,
    pub lang: String,
    pub opted_out: bool,
    pub quiet_hours: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const PREFS_COLS: &str = "id, user_id, lang, opted_out, quiet_hours, created_at, updated_at";

#[derive(Deserialize)]
struct UpsertPrefs {
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub opted_out: Option<bool>,
    /// e.g. {"start": "22:00", "end": "07:00"} — passthrough jsonb.
    #[serde(default)]
    pub quiet_hours: Option<Value>,
}

async fn get_own_prefs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Option<WaPrefsDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, WaPrefsDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {PREFS_COLS} FROM wa_prefs WHERE tenant_id = $1 AND user_id = $2"
    )))
    .bind(tenant)
    .bind(ctx.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn upsert_own_prefs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<UpsertPrefs>,
) -> Result<Json<WaPrefsDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let lang = opt_text(body.lang, 16, "lang")?;
    if let Some(qh) = body.quiet_hours.as_ref() {
        if !qh.is_object() {
            return Err(ApiError::Validation("quiet_hours_must_be_object".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, WaPrefsDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO wa_prefs (tenant_id, user_id, lang, opted_out, quiet_hours)
         VALUES ($1, $2, COALESCE($3, 'en'), COALESCE($4, FALSE), COALESCE($5, '{{}}'::jsonb))
         ON CONFLICT (tenant_id, user_id) DO UPDATE SET
            lang = COALESCE($3, wa_prefs.lang),
            opted_out = COALESCE($4, wa_prefs.opted_out),
            quiet_hours = COALESCE($5, wa_prefs.quiet_hours),
            updated_at = now()
         RETURNING {PREFS_COLS}"
    )))
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(lang)
    .bind(body.opted_out)
    .bind(body.quiet_hours)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

/// Admin listing (MembersManage): who opted out, per language splits.
async fn list_prefs_admin(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<WaPrefsDto>>, ApiError> {
    if !ctx.can_manage_members() {
        return Err(ApiError::Forbidden);
    }
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, WaPrefsDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {PREFS_COLS} FROM wa_prefs WHERE tenant_id = $1
          ORDER BY updated_at DESC, id DESC LIMIT $2 OFFSET $3"
    )))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Dunning rules + runs
// ---------------------------------------------------------------------------

const DUNNING_CHANNELS: &[&str] = &["wa", "sms", "email"];

const RULE_COLS: &str = "id, name, min_days_overdue, max_days, channel, template, active,
    created_at, updated_at";

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DunningRuleDto {
    pub id: Uuid,
    pub name: String,
    pub min_days_overdue: i32,
    pub max_days: Option<i32>,
    pub channel: String,
    pub template: String,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DunningRunDto {
    pub id: Uuid,
    pub rule_id: Uuid,
    pub status: String,
    pub stats: Value,
    pub created_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

const RUN_COLS: &str = "id, rule_id, status, stats, created_by, created_at";

#[derive(Deserialize, Default)]
struct RuleListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    active: Option<bool>,
}

#[derive(Deserialize)]
struct CreateDunningRule {
    pub name: String,
    pub min_days_overdue: i32,
    #[serde(default)]
    pub max_days: Option<i32>,
    pub channel: String,
    /// wa_templates NAME (FK-less; resolved at run time).
    pub template: String,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Deserialize)]
struct PatchDunningRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub min_days_overdue: Option<i32>,
    #[serde(default)]
    pub max_days: Option<Option<i32>>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
}

fn validate_dunning_window(min_days: i32, max_days: Option<i32>) -> Result<(), ApiError> {
    if min_days < 0 {
        return Err(ApiError::Validation("min_days_overdue_negative".into()));
    }
    if let Some(max) = max_days {
        if max < min_days {
            return Err(ApiError::Validation("max_days_below_min".into()));
        }
    }
    Ok(())
}

async fn list_dunning_rules(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RuleListQuery>,
) -> Result<Json<Vec<DunningRuleDto>>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, DunningRuleDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {RULE_COLS} FROM dunning_rules
          WHERE tenant_id = $1 AND ($2::bool IS NULL OR active = $2)
          ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(q.active)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_dunning_rule(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<DunningRuleDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DunningRuleDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {RULE_COLS} FROM dunning_rules WHERE id = $1 AND tenant_id = $2"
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

async fn create_dunning_rule(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateDunningRule>,
) -> Result<Json<DunningRuleDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = req_text(&body.name, "name", 200)?;
    validate_dunning_window(body.min_days_overdue, body.max_days)?;
    let channel = req_enum(&body.channel, DUNNING_CHANNELS, "channel")?;
    let template = req_text(&body.template, "template", 128)?;
    let active = body.active.unwrap_or(true);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DunningRuleDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO dunning_rules
            (tenant_id, name, min_days_overdue, max_days, channel, template, active)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING {RULE_COLS}"
    )))
    .bind(tenant)
    .bind(&name)
    .bind(body.min_days_overdue)
    .bind(body.max_days)
    .bind(&channel)
    .bind(&template)
    .bind(active)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_dunning_rule(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchDunningRule>,
) -> Result<Json<DunningRuleDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|v| req_text(v, "name", 200))
        .transpose()?;
    if let Some(min) = body.min_days_overdue {
        if min < 0 {
            return Err(ApiError::Validation("min_days_overdue_negative".into()));
        }
    }
    if let Some(Some(max)) = body.max_days {
        if max < 0 {
            return Err(ApiError::Validation("max_days_negative".into()));
        }
    }
    let channel = opt_enum(body.channel.as_deref(), DUNNING_CHANNELS, "channel")?;
    let template = body
        .template
        .as_deref()
        .map(|v| req_text(v, "template", 128))
        .transpose()?;
    // Cross-field (min <= max) consistency is enforced by the table CHECK;
    // violations surface as 422 via `integrity_err`.

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DunningRuleDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE dunning_rules SET
            name = COALESCE($3, name),
            min_days_overdue = COALESCE($4, min_days_overdue),
            max_days = CASE WHEN $5::bool THEN $6 ELSE max_days END,
            channel = COALESCE($7, channel),
            template = COALESCE($8, template),
            active = COALESCE($9, active),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {RULE_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(body.min_days_overdue)
    .bind(body.max_days.is_some())
    .bind(body.max_days.unwrap_or(None))
    .bind(channel)
    .bind(template)
    .bind(body.active)
    .fetch_optional(&mut *tx)
    .await
    .map_err(integrity_err)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_dunning_rule(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    // Runs cascade with the rule (dunning_runs.rule_id ON DELETE CASCADE).
    let res = sqlx::query("DELETE FROM dunning_rules WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// One overdue invoice to remind about.
#[derive(Debug, sqlx::FromRow)]
struct OverdueInvoiceRow {
    invoice_id: Uuid,
    invoice_no: String,
    balance: BigDecimal,
    due_on: chrono::NaiveDate,
    display_name: Option<String>,
    admission_no: String,
    guardian: Value,
    opted_out: bool,
    /// This invoice already got a reminder from the same template inside the
    /// suppression window — re-running the rule must not queue a duplicate.
    recent_notice: bool,
}

#[derive(Deserialize)]
struct RunDunning {
    pub rule_id: Uuid,
}

/// Hard cap on invoices scanned by one dunning run, so a single request cannot
/// hold an unbounded write transaction open. `stats.truncated` tells the
/// operator the cap was hit and the rule should be re-run.
const MAX_DUNNING_SCAN: i64 = 5_000;

/// Execute a dunning rule: scan overdue invoices
/// (`status IN ('issued','partial','overdue')`, balance > 0, overdue by at
/// least `min_days_overdue` and at most `max_days`), queue one wa_outbox row
/// per reachable guardian phone (skipping opted-out students), and record a
/// dunning_runs row with stats. Rows stay `queued` — a worker (or the mock
/// sender) performs the actual hand-off.
async fn run_dunning(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<RunDunning>,
) -> Result<Json<DunningRunDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let rule = sqlx::query_as::<_, DunningRuleDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {RULE_COLS} FROM dunning_rules WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(body.rule_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;

    // Only the WhatsApp transport exists; refuse to record a `completed` run
    // that promises an sms/e-mail delivery nothing would ever attempt.
    if rule.channel != "wa" {
        return Err(ApiError::Validation("channel_not_supported".into()));
    }

    // Template body is optional: the name stored on the rule is FK-less, so a
    // missing template still lets the run queue rows with full params. A
    // template that DOES exist must be active — a draft/archived one would
    // otherwise silently fall back to full-param rows.
    let tpl: Option<(String, String)> = sqlx::query_as(
        "SELECT body_text, status FROM wa_templates
          WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tenant)
    .bind(&rule.template)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if tpl.as_ref().is_some_and(|(_, status)| status != "active") {
        return Err(ApiError::Validation("template_not_active".into()));
    }
    let var_count = tpl.as_ref().map(|(body, _)| template_var_count(body));

    let overdue: Vec<OverdueInvoiceRow> = sqlx::query_as(
        "SELECT i.id AS invoice_id, i.invoice_no, i.balance, i.due_on,
                u.display_name, sp.admission_no, sp.guardian,
                COALESCE(wp.opted_out, FALSE) AS opted_out,
                EXISTS (SELECT 1 FROM wa_outbox o
                         WHERE o.tenant_id = i.tenant_id
                           AND o.related_id = i.id
                           AND o.event_kind = 'dunning'
                           AND o.template = $4
                           AND o.created_at > now() - interval '1 day')
                  AS recent_notice
           FROM invoices i
           JOIN student_profiles sp ON sp.id = i.student_profile_id
           LEFT JOIN users u ON u.id = sp.user_id
           LEFT JOIN wa_prefs wp
                  ON wp.tenant_id = i.tenant_id AND wp.user_id = sp.user_id
          WHERE i.tenant_id = $1
            AND i.status IN ('issued', 'partial', 'overdue')
            AND i.balance > 0
            AND i.due_on IS NOT NULL
            AND i.due_on <= CURRENT_DATE - $2::int
            AND ($3::int IS NULL OR (CURRENT_DATE - i.due_on) <= $3)
          ORDER BY i.due_on ASC, i.id ASC
          LIMIT $5",
    )
    .bind(tenant)
    .bind(rule.min_days_overdue)
    .bind(rule.max_days)
    .bind(&rule.template)
    .bind(MAX_DUNNING_SCAN)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    let mut skipped_no_phone = 0i64;
    let mut skipped_opted_out = 0i64;
    let mut skipped_recent = 0i64;
    // Collected for one set-based INSERT instead of N round trips.
    let mut phones: Vec<String> = Vec::new();
    let mut payloads: Vec<Value> = Vec::new();
    let mut invoice_ids: Vec<Uuid> = Vec::new();
    for inv in &overdue {
        if inv.opted_out {
            skipped_opted_out += 1;
            continue;
        }
        if inv.recent_notice {
            skipped_recent += 1;
            continue;
        }
        let phone = ["phone", "mobile", "whatsapp"].iter().find_map(|k| {
            inv.guardian
                .get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
        });
        let Some(phone) = phone else {
            skipped_no_phone += 1;
            continue;
        };
        let student_name = inv
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&inv.admission_no);
        let mut params: Vec<String> = vec![
            student_name.to_string(),
            inv.invoice_no.clone(),
            inv.balance.to_string(),
            inv.due_on.to_string(),
        ];
        if let Some(n) = var_count {
            params.truncate(n);
            params.resize(n, String::new());
        }
        phones.push(phone.to_string());
        payloads.push(serde_json::to_value(&params).map_err(internal)?);
        invoice_ids.push(inv.invoice_id);
    }

    let queued = phones.len() as i64;
    if queued > 0 {
        sqlx::query(
            "INSERT INTO wa_outbox
                (tenant_id, to_phone, template, params, event_kind, related_id)
             SELECT $1, t.phone, $2, t.params, 'dunning', t.invoice_id
               FROM UNNEST($3::text[], $4::jsonb[], $5::uuid[])
                 AS t(phone, params, invoice_id)",
        )
        .bind(tenant)
        .bind(&rule.template)
        .bind(phones)
        .bind(payloads)
        .bind(invoice_ids)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }

    let stats = serde_json::json!({
        "scanned": overdue.len(),
        "queued": queued,
        "skipped_no_phone": skipped_no_phone,
        "skipped_opted_out": skipped_opted_out,
        "skipped_recent": skipped_recent,
        "truncated": overdue.len() as i64 >= MAX_DUNNING_SCAN,
        "channel": rule.channel,
        "min_days_overdue": rule.min_days_overdue,
        "max_days": rule.max_days,
    });
    let run = sqlx::query_as::<_, DunningRunDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO dunning_runs (tenant_id, rule_id, status, stats, created_by)
         VALUES ($1, $2, 'completed', $3, $4)
         RETURNING {RUN_COLS}"
    )))
    .bind(tenant)
    .bind(rule.id)
    .bind(&stats)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(run))
}

#[derive(Deserialize, Default)]
struct RunListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    rule_id: Option<Uuid>,
}

async fn list_dunning_runs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RunListQuery>,
) -> Result<Json<Vec<DunningRunDto>>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, DunningRunDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLS} FROM dunning_runs
          WHERE tenant_id = $1 AND ($2::uuid IS NULL OR rule_id = $2)
          ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4"
    )))
    .bind(tenant)
    .bind(q.rule_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Finance period locks
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PeriodLockDto {
    pub id: Uuid,
    pub academic_year_id: Uuid,
    pub locked: bool,
    pub locked_by: Option<Uuid>,
    pub locked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const LOCK_COLS: &str =
    "id, academic_year_id, locked, locked_by, locked_at, created_at, updated_at";

async fn list_period_locks(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<PeriodLockDto>>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, PeriodLockDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {LOCK_COLS} FROM fin_period_locks WHERE tenant_id = $1
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3"
    )))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct UpsertPeriodLock {
    pub academic_year_id: Uuid,
    #[serde(default = "default_true")]
    pub locked: bool,
}

fn default_true() -> bool {
    true
}

/// Create or update the (tenant, academic_year) lock row in one shot.
async fn upsert_period_lock(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<UpsertPeriodLock>,
) -> Result<Json<PeriodLockDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_parent(&mut tx, tenant, "academic_years", body.academic_year_id).await?;
    let row = sqlx::query_as::<_, PeriodLockDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO fin_period_locks
            (tenant_id, academic_year_id, locked, locked_by, locked_at)
         VALUES ($1, $2, $3,
                 CASE WHEN $3 THEN $4 ELSE NULL END,
                 CASE WHEN $3 THEN now() ELSE NULL END)
         ON CONFLICT (tenant_id, academic_year_id) DO UPDATE SET
            locked = EXCLUDED.locked,
            locked_by = CASE WHEN EXCLUDED.locked THEN EXCLUDED.locked_by ELSE NULL END,
            locked_at = CASE WHEN EXCLUDED.locked THEN now() ELSE NULL END,
            updated_at = now()
         RETURNING {LOCK_COLS}"
    )))
    .bind(tenant)
    .bind(body.academic_year_id)
    .bind(body.locked)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn toggle_period_lock(
    s: AppState,
    ctx: RequestContext,
    id: Uuid,
    locked: bool,
) -> Result<Json<PeriodLockDto>, ApiError> {
    // Lock/unlock is the billing authority's switch (mirrors "with
    // BillingManage" on the gate spec).
    if !ctx.can_manage_billing() {
        return Err(ApiError::Forbidden);
    }
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, PeriodLockDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE fin_period_locks SET
            locked = $3,
            locked_by = CASE WHEN $3 THEN $4 ELSE NULL END,
            locked_at = CASE WHEN $3 THEN now() ELSE NULL END,
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {LOCK_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(locked)
    .bind(ctx.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn lock_period(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<PeriodLockDto>, ApiError> {
    toggle_period_lock(s, ctx, id, true).await
}

async fn unlock_period(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<PeriodLockDto>, ApiError> {
    toggle_period_lock(s, ctx, id, false).await
}

// ---------------------------------------------------------------------------
// Consent registry
// ---------------------------------------------------------------------------

const CONSENT_PURPOSES: &[&str] = &["attendance", "photos", "fees", "biometric", "gps", "ai"];
const CONSENT_STATUSES: &[&str] = &["granted", "withdrawn"];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ConsentDto {
    pub id: Uuid,
    pub user_id: Uuid,
    pub purpose: String,
    pub status: String,
    pub method: String,
    pub recorded_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const CONSENT_COLS: &str =
    "id, user_id, purpose, status, method, recorded_at, created_at, updated_at";

#[derive(Deserialize, Default)]
struct ConsentListQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    /// Staff view: list another member's consents (MembersManage).
    #[serde(default)]
    user_id: Option<Uuid>,
    #[serde(default)]
    purpose: Option<String>,
}

#[derive(Deserialize)]
struct UpsertConsent {
    pub purpose: String,
    #[serde(default = "default_consent_status")]
    pub status: String,
    /// How consent was captured: "self", "paper", "otp", ...
    #[serde(default = "default_consent_method")]
    pub method: String,
    /// Staff may record consent on behalf of a member (MembersManage).
    #[serde(default)]
    pub user_id: Option<Uuid>,
}

fn default_consent_status() -> String {
    "granted".to_string()
}

fn default_consent_method() -> String {
    "self".to_string()
}

async fn list_consents(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ConsentListQuery>,
) -> Result<Json<Vec<ConsentDto>>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let subject = match q.user_id {
        Some(uid) if uid != ctx.user_id => {
            // Staff view of a member's consent ledger.
            if !ctx.can_manage_members() {
                return Err(ApiError::Forbidden);
            }
            uid
        }
        _ => ctx.user_id,
    };
    if let Some(p) = q.purpose.as_deref() {
        req_enum(p, CONSENT_PURPOSES, "purpose")?;
    }
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, ConsentDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {CONSENT_COLS} FROM consent_registry
          WHERE tenant_id = $1 AND user_id = $2
            AND ($3::text IS NULL OR purpose = $3)
          ORDER BY purpose ASC LIMIT $4 OFFSET $5"
    )))
    .bind(tenant)
    .bind(subject)
    .bind(q.purpose.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

/// Grant/withdraw one purpose (upsert on tenant+user+purpose). Each update
/// refreshes `recorded_at` so the registry keeps the latest capture.
async fn upsert_consent(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<UpsertConsent>,
) -> Result<Json<ConsentDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let purpose = req_enum(&body.purpose, CONSENT_PURPOSES, "purpose")?;
    let status = req_enum(&body.status, CONSENT_STATUSES, "status")?;
    let method = req_text(&body.method, "method", 64)?;
    let subject = match body.user_id {
        Some(uid) if uid != ctx.user_id => {
            if !ctx.can_manage_members() {
                return Err(ApiError::Forbidden);
            }
            uid
        }
        _ => ctx.user_id,
    };
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, ConsentDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO consent_registry (tenant_id, user_id, purpose, status, method, recorded_at)
         VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (tenant_id, user_id, purpose) DO UPDATE SET
            status = EXCLUDED.status,
            method = EXCLUDED.method,
            recorded_at = now(),
            updated_at = now()
         RETURNING {CONSENT_COLS}"
    )))
    .bind(tenant)
    .bind(subject)
    .bind(&purpose)
    .bind(&status)
    .bind(&method)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// BI dashboards (definition jsonb passthrough)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DashboardDto {
    pub id: Uuid,
    pub name: String,
    pub definition: Value,
    pub created_by: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const DASH_COLS: &str = "id, name, definition, created_by, created_at, updated_at";

/// BI read gate: OrgManage OR Teach (admins curate; teachers consume).
fn require_bi_read(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    if !(ctx.can_manage_organization() || ctx.can_teach()) {
        return Err(ApiError::Forbidden);
    }
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

#[derive(Deserialize)]
struct CreateDashboard {
    pub name: String,
    #[serde(default = "default_definition")]
    pub definition: Value,
}

#[derive(Deserialize)]
struct PatchDashboard {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub definition: Option<Value>,
}

fn default_definition() -> Value {
    Value::Object(Default::default())
}

async fn list_dashboards(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<DashboardDto>>, ApiError> {
    let tenant = require_bi_read(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, DashboardDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DASH_COLS} FROM bi_dashboards WHERE tenant_id = $1
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3"
    )))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_dashboard(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<DashboardDto>, ApiError> {
    let tenant = require_bi_read(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DashboardDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DASH_COLS} FROM bi_dashboards WHERE id = $1 AND tenant_id = $2"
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

async fn create_dashboard(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateDashboard>,
) -> Result<Json<DashboardDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = req_text(&body.name, "name", 200)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DashboardDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bi_dashboards (tenant_id, name, definition, created_by)
         VALUES ($1, $2, $3, $4)
         RETURNING {DASH_COLS}"
    )))
    .bind(tenant)
    .bind(&name)
    .bind(&body.definition)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_dashboard(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchDashboard>,
) -> Result<Json<DashboardDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|v| req_text(v, "name", 200))
        .transpose()?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, DashboardDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE bi_dashboards SET
            name = COALESCE($3, name),
            definition = COALESCE($4, definition),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {DASH_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(body.definition)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_dashboard(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM bi_dashboards WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Vendor DPAs
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct VendorDpaDto {
    pub id: Uuid,
    pub vendor: String,
    pub scope: String,
    pub signed_on: Option<chrono::NaiveDate>,
    pub expires_on: Option<chrono::NaiveDate>,
    pub doc_key: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const DPA_COLS: &str = "id, vendor, scope, signed_on, expires_on, doc_key, created_at, updated_at";

#[derive(Deserialize)]
struct CreateVendorDpa {
    pub vendor: String,
    pub scope: String,
    #[serde(default)]
    pub signed_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub expires_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub doc_key: Option<String>,
}

#[derive(Deserialize)]
struct PatchVendorDpa {
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub signed_on: Option<Option<chrono::NaiveDate>>,
    #[serde(default)]
    pub expires_on: Option<Option<chrono::NaiveDate>>,
    #[serde(default)]
    pub doc_key: Option<Option<String>>,
}

fn validate_dpa_dates(
    signed_on: Option<chrono::NaiveDate>,
    expires_on: Option<chrono::NaiveDate>,
) -> Result<(), ApiError> {
    if let (Some(signed), Some(expires)) = (signed_on, expires_on) {
        if expires < signed {
            return Err(ApiError::Validation("expires_on_before_signed_on".into()));
        }
    }
    Ok(())
}

async fn list_vendor_dpas(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<VendorDpaDto>>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, VendorDpaDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DPA_COLS} FROM vendor_dpas WHERE tenant_id = $1
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3"
    )))
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn get_vendor_dpa(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<VendorDpaDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, VendorDpaDto>(sqlx::AssertSqlSafe(format!(
        "SELECT {DPA_COLS} FROM vendor_dpas WHERE id = $1 AND tenant_id = $2"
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

async fn create_vendor_dpa(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateVendorDpa>,
) -> Result<Json<VendorDpaDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let vendor = req_text(&body.vendor, "vendor", 200)?;
    let scope = req_text(&body.scope, "scope", 2000)?;
    let doc_key = opt_text(body.doc_key, 1024, "doc_key")?;
    validate_dpa_dates(body.signed_on, body.expires_on)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, VendorDpaDto>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO vendor_dpas (tenant_id, vendor, scope, signed_on, expires_on, doc_key)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {DPA_COLS}"
    )))
    .bind(tenant)
    .bind(&vendor)
    .bind(&scope)
    .bind(body.signed_on)
    .bind(body.expires_on)
    .bind(doc_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(integrity_err)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn patch_vendor_dpa(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchVendorDpa>,
) -> Result<Json<VendorDpaDto>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let vendor = body
        .vendor
        .as_deref()
        .map(|v| req_text(v, "vendor", 200))
        .transpose()?;
    let scope = body
        .scope
        .as_deref()
        .map(|v| req_text(v, "scope", 2000))
        .transpose()?;
    let doc_key = match &body.doc_key {
        None => None,
        Some(None) => Some(None),
        Some(Some(k)) => Some(opt_text(Some(k.clone()), 1024, "doc_key")?),
    };
    // Cross-field date consistency is enforced by the table CHECK; violations
    // surface as 422 via `integrity_err`.

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, VendorDpaDto>(sqlx::AssertSqlSafe(format!(
        "UPDATE vendor_dpas SET
            vendor = COALESCE($3, vendor),
            scope = COALESCE($4, scope),
            signed_on = CASE WHEN $5::bool THEN $6 ELSE signed_on END,
            expires_on = CASE WHEN $7::bool THEN $8 ELSE expires_on END,
            doc_key = CASE WHEN $9::bool THEN $10 ELSE doc_key END,
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING {DPA_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(vendor)
    .bind(scope)
    .bind(body.signed_on.is_some())
    .bind(body.signed_on.unwrap_or(None))
    .bind(body.expires_on.is_some())
    .bind(body.expires_on.unwrap_or(None))
    .bind(body.doc_key.is_some())
    .bind(doc_key.flatten())
    .fetch_optional(&mut *tx)
    .await
    .map_err(integrity_err)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_vendor_dpa(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM vendor_dpas WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// UDISE export
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct UdiseQuery {
    /// Filter the student counts to one academic year; staff/rooms are
    /// year-agnostic.
    #[serde(default)]
    academic_year_id: Option<Uuid>,
}

/// Build a tolerant UDISE-style snapshot JSON: student/staff/room counts with
/// by-status / by-type / by-kind breakdowns. All aggregates are computed in
/// SQL so absent groups simply collapse to `{}` / `0` instead of erroring.
async fn udise_export(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<UdiseQuery>,
) -> Result<Json<Value>, ApiError> {
    let tenant = require_org_or_billing(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let academic_year = match q.academic_year_id {
        Some(year_id) => {
            let row: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT id, name FROM academic_years WHERE id = $1 AND tenant_id = $2",
            )
            .bind(year_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            Some(row.ok_or(ApiError::Validation("academic_year_not_found".into()))?)
        }
        None => None,
    };

    let (students_total, students_by_status): (i64, Value) = sqlx::query_as(
        "SELECT count(*) AS total,
                COALESCE(jsonb_object_agg(st, c), '{}'::jsonb) AS by_status
           FROM (SELECT status AS st, count(*) AS c
                   FROM student_profiles
                  WHERE tenant_id = $1
                    AND ($2::uuid IS NULL OR academic_year_id = $2)
                  GROUP BY status) sb",
    )
    .bind(tenant)
    .bind(q.academic_year_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let (staff_total, staff_active, staff_by_type): (i64, i64, Value) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM staff_profiles WHERE tenant_id = $1) AS total,
                (SELECT count(*) FROM staff_profiles
                  WHERE tenant_id = $1 AND status = 'active') AS active,
                (SELECT COALESCE(jsonb_object_agg(employment_type, c), '{}'::jsonb)
                   FROM (SELECT employment_type, count(*) AS c
                           FROM staff_profiles WHERE tenant_id = $1
                          GROUP BY employment_type) st) AS by_type",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let (rooms_total, rooms_capacity, rooms_by_kind): (i64, i64, Value) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM rooms WHERE tenant_id = $1 AND active) AS total,
                (SELECT COALESCE(sum(capacity), 0) FROM rooms
                  WHERE tenant_id = $1 AND active) AS capacity,
                (SELECT COALESCE(jsonb_object_agg(kind, c), '{}'::jsonb)
                   FROM (SELECT kind, count(*) AS c
                           FROM rooms WHERE tenant_id = $1 AND active
                          GROUP BY kind) rk) AS by_kind",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;

    let payload = serde_json::json!({
        "report": "udise",
        "academic_year": academic_year
            .map(|(id, name)| serde_json::json!({"id": id, "name": name})),
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "students": {
            "total": students_total,
            "by_status": students_by_status,
        },
        "staff": {
            "total": staff_total,
            "active": staff_active,
            "by_employment_type": staff_by_type,
        },
        "infrastructure": {
            "rooms_total": rooms_total,
            "rooms_capacity": rooms_capacity,
            "rooms_by_kind": rooms_by_kind,
        },
    });
    Ok(Json(payload))
}

// ---------------------------------------------------------------------------
// Tests (pure helpers — no DB)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{template_var_count, valid_e164};

    #[test]
    fn counts_positional_vars() {
        assert_eq!(template_var_count("no vars"), 0);
        assert_eq!(template_var_count("Dear {{1}}, fee {{2}} due {{3}}"), 3);
        assert_eq!(template_var_count("{{1}} used twice {{1}} + {{2}}"), 2);
        assert_eq!(template_var_count("unbalanced {{1"), 0);
        assert_eq!(template_var_count("named {{name}} is not positional"), 0);
    }

    #[test]
    fn e164_guard_rejects_junk() {
        assert!(valid_e164("+919876543210"));
        assert!(valid_e164("+12345678"));
        assert!(valid_e164("+123456789012345"));
        // Missing '+', too short, too long, or non-digits.
        assert!(!valid_e164("919876543210"));
        assert!(!valid_e164("+1234567"));
        assert!(!valid_e164("+1234567890123456"));
        assert!(!valid_e164("+91 98765 43210"));
        assert!(!valid_e164("+91-9876543210"));
        assert!(!valid_e164("+"));
        assert!(!valid_e164(""));
    }
}
