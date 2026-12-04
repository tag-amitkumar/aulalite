// crates/backend/src/handlers/erp_finance.rs
//
// Phase 3 ERP Finance: full fees/finance ledger with offline payments for big
// orgs. DELIBERATELY distinct from the Stripe-subscription billing API in
// handlers/billing.rs (routes /v1/admin/billing*, table names plans /
// subscriptions / stripe_events): every table and route here uses its own
// `fee_*` / `invoice*` / `payment` / `refund` / `expense` names so the two
// systems can never collide.
//
// Routes (all under the authed router; finance-staff only — BillingManage OR
// OrganizationManage capability):
//   * GET    /v1/fee-structures
//   * POST   /v1/fee-structures
//   * GET    /v1/fee-structures/{id}
//   * PATCH  /v1/fee-structures/{id}
//   * DELETE /v1/fee-structures/{id}
//   * GET    /v1/fee-structures/{id}/components
//   * POST   /v1/fee-structures/{id}/components
//   * PATCH  /v1/fee-structures/{id}/components/{component_id}
//   * DELETE /v1/fee-structures/{id}/components/{component_id}
//   * GET    /v1/fee-discounts
//   * POST   /v1/fee-discounts
//   * PATCH  /v1/fee-discounts/{id}
//   * DELETE /v1/fee-discounts/{id}
//   * POST   /v1/invoices/generate            (bulk, idempotent per student+structure)
//   * GET    /v1/invoices                     (?student_profile_id & ?status & ?overdue)
//   * GET    /v1/invoices/{id}
//   * PATCH  /v1/invoices/{id}                (issue draft / cancel)
//   * GET    /v1/students/{id}/ledger
//   * POST   /v1/invoices/{id}/payments       (record offline payment, transactional)
//   * POST   /v1/payments/{id}/refund
//   * GET    /v1/expenses
//   * POST   /v1/expenses
//   * DELETE /v1/expenses/{id}
//   * GET    /v1/finance/summary              (aggregate SQL)
//
// WIRING (returned as a snippet, NOT applied — mod.rs / lib.rs are untouched):
//   // crates/backend/src/handlers/mod.rs
//   pub mod erp_finance;
//   // crates/backend/src/lib.rs, inside the authed router builder:
//   .merge(handlers::erp_finance::routes())
//
// Money uses NUMERIC(12,2) <-> sqlx::types::BigDecimal (never f64 in storage);
// inputs accept a JSON string or number and are validated >= 0 server-side.
// Every read/write runs inside `db::begin_with_context` (sets the RLS GUCs)
// AND filters on tenant_id explicitly (defence-in-depth). Uses ONLY runtime
// sqlx (no compile-time macros — there is no DATABASE_URL at build).

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::{routing, Json, Router};
use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::types::BigDecimal;
use std::collections::BTreeMap;
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/fee-structures",
            routing::get(list_structures).post(create_structure),
        )
        .route(
            "/v1/fee-structures/{id}",
            routing::get(get_structure)
                .patch(patch_structure)
                .delete(delete_structure),
        )
        .route(
            "/v1/fee-structures/{id}/components",
            routing::get(list_components).post(create_component),
        )
        .route(
            "/v1/fee-structures/{id}/components/{component_id}",
            routing::patch(patch_component).delete(delete_component),
        )
        .route(
            "/v1/fee-discounts",
            routing::get(list_discounts).post(create_discount),
        )
        .route(
            "/v1/fee-discounts/{id}",
            routing::patch(patch_discount).delete(delete_discount),
        )
        .route("/v1/invoices/generate", routing::post(generate_invoices))
        .route("/v1/invoices", routing::get(list_invoices))
        .route(
            "/v1/invoices/{id}",
            routing::get(get_invoice).patch(patch_invoice),
        )
        .route("/v1/invoices/{id}/payments", routing::post(record_payment))
        .route("/v1/payments/{id}/refund", routing::post(refund_payment))
        .route("/v1/students/{id}/ledger", routing::get(student_ledger))
        .route(
            "/v1/expenses",
            routing::get(list_expenses).post(create_expense),
        )
        .route("/v1/expenses/{id}", routing::delete(delete_expense))
        .route("/v1/finance/summary", routing::get(finance_summary))
}

// ---------------------------------------------------------------------------
// Auth + shared helpers
// ---------------------------------------------------------------------------

/// Finance gate: BillingManage OR OrganizationManage. Returns the tenant.
fn require_finance(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    if !(ctx.can_manage_billing() || ctx.can_manage_organization()) {
        return Err(ApiError::Forbidden);
    }
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 100;

fn clamp_limit(v: Option<i64>) -> i64 {
    v.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

fn clamp_offset(v: Option<i64>) -> i64 {
    v.unwrap_or(0).max(0)
}

fn zero() -> BigDecimal {
    BigDecimal::from(0)
}

/// Largest magnitude a NUMERIC(12,2) column can hold. Every money column in
/// `migrations/20260911000003_erp_finance.sql` is NUMERIC(12,2), so a bigger
/// value raises SQLSTATE 22003 at write time — a 500 for what is really a bad
/// request.
const MONEY_ABS_MAX: &str = "9999999999.99";

fn require_in_range(v: &BigDecimal, field: &str) -> Result<(), ApiError> {
    let max = BigDecimal::from_str(MONEY_ABS_MAX)
        .map_err(|_| ApiError::Internal("money_bound_unparseable".into()))?;
    if v.abs() > max {
        return Err(ApiError::Validation(format!("{field}_out_of_range")));
    }
    Ok(())
}

fn require_non_negative(v: &BigDecimal, field: &str) -> Result<(), ApiError> {
    if *v < zero() {
        return Err(ApiError::Validation(format!("{field}_negative")));
    }
    require_in_range(v, field)
}

fn require_positive(v: &BigDecimal, field: &str) -> Result<(), ApiError> {
    if *v <= zero() {
        return Err(ApiError::Validation(format!("{field}_must_be_positive")));
    }
    require_in_range(v, field)
}

/// Accept money as a JSON string ("1200.50") or number (1200.50); always stored
/// as NUMERIC via BigDecimal so serialization never loses paise.
fn de_money<'de, D: Deserializer<'de>>(d: D) -> Result<BigDecimal, D::Error> {
    struct MoneyVisitor;
    impl<'de> Visitor<'de> for MoneyVisitor {
        type Value = BigDecimal;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a decimal amount as string or number")
        }
        fn visit_str<E: DeError>(self, v: &str) -> Result<BigDecimal, E> {
            BigDecimal::from_str(v.trim()).map_err(|_| E::custom("invalid_decimal"))
        }
        fn visit_string<E: DeError>(self, v: String) -> Result<BigDecimal, E> {
            self.visit_str(&v)
        }
        fn visit_i64<E: DeError>(self, v: i64) -> Result<BigDecimal, E> {
            Ok(BigDecimal::from(v))
        }
        fn visit_u64<E: DeError>(self, v: u64) -> Result<BigDecimal, E> {
            Ok(BigDecimal::from(v))
        }
        fn visit_f64<E: DeError>(self, v: f64) -> Result<BigDecimal, E> {
            BigDecimal::from_str(&v.to_string()).map_err(|_| E::custom("invalid_decimal"))
        }
    }
    d.deserialize_any(MoneyVisitor)
}

fn de_opt_money<'de, D: Deserializer<'de>>(d: D) -> Result<Option<BigDecimal>, D::Error> {
    struct OptMoneyVisitor;
    impl<'de> Visitor<'de> for OptMoneyVisitor {
        type Value = Option<BigDecimal>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an optional decimal amount as string or number")
        }
        fn visit_none<E: DeError>(self) -> Result<Option<BigDecimal>, E> {
            Ok(None)
        }
        fn visit_unit<E: DeError>(self) -> Result<Option<BigDecimal>, E> {
            Ok(None)
        }
        fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Option<BigDecimal>, D2::Error> {
            de_money(d).map(Some)
        }
        // serde_json calls these directly for present values (Option's
        // deserialize_option forwards the inner value here).
        fn visit_str<E: DeError>(self, v: &str) -> Result<Option<BigDecimal>, E> {
            BigDecimal::from_str(v.trim())
                .map(Some)
                .map_err(|_| E::custom("invalid_decimal"))
        }
        fn visit_string<E: DeError>(self, v: String) -> Result<Option<BigDecimal>, E> {
            self.visit_str(&v)
        }
        fn visit_i64<E: DeError>(self, v: i64) -> Result<Option<BigDecimal>, E> {
            Ok(Some(BigDecimal::from(v)))
        }
        fn visit_u64<E: DeError>(self, v: u64) -> Result<Option<BigDecimal>, E> {
            Ok(Some(BigDecimal::from(v)))
        }
        fn visit_f64<E: DeError>(self, v: f64) -> Result<Option<BigDecimal>, E> {
            BigDecimal::from_str(&v.to_string())
                .map(Some)
                .map_err(|_| E::custom("invalid_decimal"))
        }
    }
    d.deserialize_option(OptMoneyVisitor)
}

fn gen_invoice_no() -> String {
    format!(
        "INV-{}",
        Uuid::new_v4().simple().to_string()[..8].to_uppercase()
    )
}

fn gen_receipt_no() -> String {
    format!(
        "RCP-{}",
        Uuid::new_v4().simple().to_string()[..8].to_uppercase()
    )
}

fn is_unique_violation_on(e: &sqlx::Error, constraint_fragment: &str) -> bool {
    match e {
        sqlx::Error::Database(dbe) => {
            dbe.code().as_deref() == Some("23505")
                && dbe
                    .constraint()
                    .is_some_and(|c| c.contains(constraint_fragment))
        }
        _ => false,
    }
}

fn integrity_err(e: sqlx::Error, conflict_code: &str) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict(conflict_code.into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            // NUMERIC(12,2) overflow: a bad amount, never a server fault.
            // `require_in_range` catches this up front; this is the backstop
            // for derived figures (totals, balances).
            Some("22003") => return ApiError::Validation("amount_out_of_range".into()),
            _ => {}
        }
    }
    ApiError::Internal(e.to_string())
}

fn day_start(d: chrono::NaiveDate) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    d.and_hms_opt(0, 0, 0)
        .map(|n| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(n, chrono::Utc))
        .ok_or_else(|| ApiError::Validation("invalid_date".into()))
}

fn day_end(d: chrono::NaiveDate) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    d.and_hms_opt(23, 59, 59)
        .map(|n| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(n, chrono::Utc))
        .ok_or_else(|| ApiError::Validation("invalid_date".into()))
}

fn non_empty(s: &str, field: &str, max: usize) -> Result<String, ApiError> {
    let v = s.trim().to_string();
    if v.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if v.chars().count() > max {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(v)
}

// ---------------------------------------------------------------------------
// Fee structures
// ---------------------------------------------------------------------------

/// Tenant-scoped existence probe for a fee structure's Phase 1 scope columns.
///
/// The FKs in `migrations/20260911000003_erp_finance.sql` are single-column and
/// Postgres referential-integrity checks bypass RLS by design, so a foreign
/// tenant's `academic_years` / `programs` / `batches` id satisfies the FK. The
/// structure would then carry a scope no tenant-scoped read can resolve, and
/// the owning tenant deleting that row would silently NULL this tenant's scope.
/// Table names come from a closed call-site set, never from user input.
async fn require_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    table: &'static str,
    id: Uuid,
) -> Result<(), ApiError> {
    debug_assert!(matches!(table, "academic_years" | "programs" | "batches"));
    let exists: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if exists.is_none() {
        return Err(ApiError::Validation(format!("{table}_not_found")));
    }
    Ok(())
}

/// Validate every supplied scope id against the caller's tenant.
async fn require_structure_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    academic_year_id: Option<Uuid>,
    program_id: Option<Uuid>,
    batch_id: Option<Uuid>,
) -> Result<(), ApiError> {
    if let Some(year) = academic_year_id {
        require_scope(tx, tenant, "academic_years", year).await?;
    }
    if let Some(program) = program_id {
        require_scope(tx, tenant, "programs", program).await?;
    }
    if let Some(batch) = batch_id {
        require_scope(tx, tenant, "batches", batch).await?;
    }
    Ok(())
}

#[derive(Debug, sqlx::FromRow)]
struct FeeStructureRow {
    id: Uuid,
    academic_year_id: Option<Uuid>,
    program_id: Option<Uuid>,
    batch_id: Option<Uuid>,
    name: String,
    currency: String,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct FeeStructureDto {
    pub id: Uuid,
    pub academic_year_id: Option<Uuid>,
    pub program_id: Option<Uuid>,
    pub batch_id: Option<Uuid>,
    pub name: String,
    pub currency: String,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<FeeStructureRow> for FeeStructureDto {
    fn from(r: FeeStructureRow) -> Self {
        Self {
            id: r.id,
            academic_year_id: r.academic_year_id,
            program_id: r.program_id,
            batch_id: r.batch_id,
            name: r.name,
            currency: r.currency,
            active: r.active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateStructure {
    pub name: String,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub academic_year_id: Option<Uuid>,
    #[serde(default)]
    pub program_id: Option<Uuid>,
    #[serde(default)]
    pub batch_id: Option<Uuid>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

async fn list_structures(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<FeeStructureDto>>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<FeeStructureRow> = sqlx::query_as(
        "SELECT id, academic_year_id, program_id, batch_id, name, currency, \
                active, created_at, updated_at \
           FROM fee_structures WHERE tenant_id = $1 \
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(clamp_limit(q.limit))
    .bind(clamp_offset(q.offset))
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(FeeStructureDto::from).collect()))
}

async fn create_structure(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateStructure>,
) -> Result<Json<FeeStructureDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = non_empty(&body.name, "name", 200)?;
    let currency = body
        .currency
        .unwrap_or_else(|| "INR".to_string())
        .trim()
        .to_uppercase();
    if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_uppercase()) {
        return Err(ApiError::Validation(
            "currency_must_be_3_letter_code".into(),
        ));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    require_structure_scope(
        &mut tx,
        tenant,
        body.academic_year_id,
        body.program_id,
        body.batch_id,
    )
    .await?;
    let row: FeeStructureRow = sqlx::query_as(
        "INSERT INTO fee_structures \
            (tenant_id, academic_year_id, program_id, batch_id, name, currency, active) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, academic_year_id, program_id, batch_id, name, currency, \
                   active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.academic_year_id)
    .bind(body.program_id)
    .bind(body.batch_id)
    .bind(&name)
    .bind(&currency)
    .bind(body.active.unwrap_or(true))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeStructureDto::from(row)))
}

async fn get_structure(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<FeeStructureDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<FeeStructureRow> = sqlx::query_as(
        "SELECT id, academic_year_id, program_id, batch_id, name, currency, \
                active, created_at, updated_at \
           FROM fee_structures WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeStructureDto::from(row.ok_or(ApiError::NotFound)?)))
}

#[derive(Debug, Deserialize)]
pub struct PatchStructure {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub academic_year_id: Option<Uuid>,
    #[serde(default)]
    pub program_id: Option<Uuid>,
    #[serde(default)]
    pub batch_id: Option<Uuid>,
}

async fn patch_structure(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchStructure>,
) -> Result<Json<FeeStructureDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|n| non_empty(n, "name", 200))
        .transpose()?;
    let currency = body
        .currency
        .as_deref()
        .map(|c| {
            let v = c.trim().to_uppercase();
            if v.len() != 3 || !v.chars().all(|ch| ch.is_ascii_uppercase()) {
                return Err(ApiError::Validation(
                    "currency_must_be_3_letter_code".into(),
                ));
            }
            Ok(v)
        })
        .transpose()?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    require_structure_scope(
        &mut tx,
        tenant,
        body.academic_year_id,
        body.program_id,
        body.batch_id,
    )
    .await?;
    let row: Option<FeeStructureRow> = sqlx::query_as(
        "UPDATE fee_structures SET \
            name = COALESCE($3, name), currency = COALESCE($4, currency), \
            active = COALESCE($5, active), \
            academic_year_id = COALESCE($6, academic_year_id), \
            program_id = COALESCE($7, program_id), \
            batch_id = COALESCE($8, batch_id), updated_at = now() \
         WHERE id = $1 AND tenant_id = $2 \
         RETURNING id, academic_year_id, program_id, batch_id, name, currency, \
                   active, created_at, updated_at",
    )
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(currency)
    .bind(body.active)
    .bind(body.academic_year_id)
    .bind(body.program_id)
    .bind(body.batch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeStructureDto::from(row.ok_or(ApiError::NotFound)?)))
}

async fn delete_structure(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Refuse when invoices snapshot this structure (ON DELETE RESTRICT would
    // 500; surface a clean 409 instead).
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM invoices WHERE fee_structure_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if used > 0 {
        return Err(ApiError::Conflict("structure_has_invoices".into()));
    }
    let res = sqlx::query("DELETE FROM fee_structures WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Fee components (nested under a structure)
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct FeeComponentRow {
    id: Uuid,
    fee_structure_id: Uuid,
    name: String,
    amount: BigDecimal,
    due_on: Option<chrono::NaiveDate>,
    sort_order: i32,
    refundable: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct FeeComponentDto {
    pub id: Uuid,
    pub fee_structure_id: Uuid,
    pub name: String,
    pub amount: BigDecimal,
    pub due_on: Option<chrono::NaiveDate>,
    pub sort_order: i32,
    pub refundable: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<FeeComponentRow> for FeeComponentDto {
    fn from(r: FeeComponentRow) -> Self {
        Self {
            id: r.id,
            fee_structure_id: r.fee_structure_id,
            name: r.name,
            amount: r.amount,
            due_on: r.due_on,
            sort_order: r.sort_order,
            refundable: r.refundable,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateComponent {
    pub name: String,
    #[serde(deserialize_with = "de_money")]
    pub amount: BigDecimal,
    #[serde(default)]
    pub due_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub sort_order: Option<i32>,
    #[serde(default)]
    pub refundable: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PatchComponent {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "de_opt_money")]
    pub amount: Option<BigDecimal>,
    #[serde(default)]
    pub due_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub sort_order: Option<i32>,
    #[serde(default)]
    pub refundable: Option<bool>,
}

async fn ensure_structure(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<(), ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM fee_structures WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !exists {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

async fn list_components(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<FeeComponentDto>>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ensure_structure(&mut tx, tenant, id).await?;
    let rows: Vec<FeeComponentRow> = sqlx::query_as(
        "SELECT id, fee_structure_id, name, amount, due_on, sort_order, \
                refundable, created_at, updated_at \
           FROM fee_components \
          WHERE fee_structure_id = $1 AND tenant_id = $2 \
          ORDER BY sort_order ASC, created_at ASC, id ASC",
    )
    .bind(id)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(FeeComponentDto::from).collect()))
}

async fn create_component(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateComponent>,
) -> Result<Json<FeeComponentDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = non_empty(&body.name, "name", 200)?;
    require_non_negative(&body.amount, "amount")?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ensure_structure(&mut tx, tenant, id).await?;
    let row: FeeComponentRow = sqlx::query_as(
        "INSERT INTO fee_components \
            (tenant_id, fee_structure_id, name, amount, due_on, sort_order, refundable) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, fee_structure_id, name, amount, due_on, sort_order, \
                   refundable, created_at, updated_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(&name)
    .bind(&body.amount)
    .bind(body.due_on)
    .bind(body.sort_order.unwrap_or(0))
    .bind(body.refundable.unwrap_or(false))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeComponentDto::from(row)))
}

async fn patch_component(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, component_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<PatchComponent>,
) -> Result<Json<FeeComponentDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|n| non_empty(n, "name", 200))
        .transpose()?;
    if let Some(a) = body.amount.as_ref() {
        require_non_negative(a, "amount")?;
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<FeeComponentRow> = sqlx::query_as(
        "UPDATE fee_components SET name = COALESCE($4, name), \
            amount = COALESCE($5, amount), due_on = COALESCE($6, due_on), \
            sort_order = COALESCE($7, sort_order), \
            refundable = COALESCE($8, refundable), updated_at = now() \
         WHERE id = $1 AND fee_structure_id = $2 AND tenant_id = $3 \
         RETURNING id, fee_structure_id, name, amount, due_on, sort_order, \
                   refundable, created_at, updated_at",
    )
    .bind(component_id)
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(body.amount.as_ref())
    .bind(body.due_on)
    .bind(body.sort_order)
    .bind(body.refundable)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeComponentDto::from(row.ok_or(ApiError::NotFound)?)))
}

async fn delete_component(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, component_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let res = sqlx::query(
        "DELETE FROM fee_components WHERE id = $1 AND fee_structure_id = $2 AND tenant_id = $3",
    )
    .bind(component_id)
    .bind(id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Fee discounts
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct FeeDiscountRow {
    id: Uuid,
    name: String,
    kind: String,
    value: BigDecimal,
    scholarship: bool,
    criteria: serde_json::Value,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct FeeDiscountDto {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub value: BigDecimal,
    pub scholarship: bool,
    pub criteria: serde_json::Value,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<FeeDiscountRow> for FeeDiscountDto {
    fn from(r: FeeDiscountRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            kind: r.kind,
            value: r.value,
            scholarship: r.scholarship,
            criteria: r.criteria,
            active: r.active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateDiscount {
    pub name: String,
    pub kind: String,
    #[serde(deserialize_with = "de_money")]
    pub value: BigDecimal,
    #[serde(default)]
    pub scholarship: Option<bool>,
    #[serde(default)]
    pub criteria: Option<serde_json::Value>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PatchDiscount {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "de_opt_money")]
    pub value: Option<BigDecimal>,
    #[serde(default)]
    pub scholarship: Option<bool>,
    #[serde(default)]
    pub criteria: Option<serde_json::Value>,
    #[serde(default)]
    pub active: Option<bool>,
}

fn validate_discount(kind: &str, value: &BigDecimal) -> Result<(), ApiError> {
    if !matches!(kind, "percent" | "fixed") {
        return Err(ApiError::Validation("kind_must_be_percent_or_fixed".into()));
    }
    require_non_negative(value, "value")?;
    if kind == "percent" {
        let hundred = BigDecimal::from(100);
        if value > &hundred {
            return Err(ApiError::Validation("percent_value_above_100".into()));
        }
    }
    Ok(())
}

async fn list_discounts(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<FeeDiscountDto>>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<FeeDiscountRow> = sqlx::query_as(
        "SELECT id, name, kind, value, scholarship, criteria, active, \
                created_at, updated_at \
           FROM fee_discounts WHERE tenant_id = $1 \
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(clamp_limit(q.limit))
    .bind(clamp_offset(q.offset))
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(FeeDiscountDto::from).collect()))
}

async fn create_discount(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateDiscount>,
) -> Result<Json<FeeDiscountDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = non_empty(&body.name, "name", 200)?;
    let kind = body.kind.trim().to_string();
    validate_discount(&kind, &body.value)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: FeeDiscountRow = sqlx::query_as(
        "INSERT INTO fee_discounts \
            (tenant_id, name, kind, value, scholarship, criteria, active) \
         VALUES ($1,$2,$3,$4,$5,COALESCE($6,'{}'),$7) \
         RETURNING id, name, kind, value, scholarship, criteria, active, \
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(&name)
    .bind(&kind)
    .bind(&body.value)
    .bind(body.scholarship.unwrap_or(false))
    .bind(body.criteria.as_ref())
    .bind(body.active.unwrap_or(true))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeDiscountDto::from(row)))
}

async fn patch_discount(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchDiscount>,
) -> Result<Json<FeeDiscountDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let name = body
        .name
        .as_deref()
        .map(|n| non_empty(n, "name", 200))
        .transpose()?;
    if let Some(k) = body.kind.as_deref() {
        if !matches!(k.trim(), "percent" | "fixed") {
            return Err(ApiError::Validation("kind_must_be_percent_or_fixed".into()));
        }
    }
    if let Some(v) = body.value.as_ref() {
        require_non_negative(v, "value")?;
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: Option<FeeDiscountRow> = sqlx::query_as(
        "UPDATE fee_discounts SET name = COALESCE($3, name), \
            kind = COALESCE($4, kind), value = COALESCE($5, value), \
            scholarship = COALESCE($6, scholarship), \
            criteria = COALESCE($7, criteria), active = COALESCE($8, active), \
            updated_at = now() \
         WHERE id = $1 AND tenant_id = $2 \
         RETURNING id, name, kind, value, scholarship, criteria, active, \
                   created_at, updated_at",
    )
    .bind(id)
    .bind(tenant)
    .bind(name)
    .bind(body.kind.as_deref().map(str::trim))
    .bind(body.value.as_ref())
    .bind(body.scholarship)
    .bind(body.criteria.as_ref())
    .bind(body.active)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row = row.ok_or(ApiError::NotFound)?;
    // Cross-field guard the CHECK can't express across updates: a percent
    // discount must stay within 0..=100 after the patch.
    validate_discount(&row.kind, &row.value)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(FeeDiscountDto::from(row)))
}

async fn delete_discount(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM invoice_discounts WHERE discount_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if used > 0 {
        return Err(ApiError::Conflict("discount_in_use".into()));
    }
    let res = sqlx::query("DELETE FROM fee_discounts WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Invoices
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct InvoiceRow {
    id: Uuid,
    fee_structure_id: Option<Uuid>,
    invoice_no: String,
    student_profile_id: Uuid,
    academic_year_id: Option<Uuid>,
    total: BigDecimal,
    discount_total: BigDecimal,
    tax_total: BigDecimal,
    payable: BigDecimal,
    paid: BigDecimal,
    balance: Option<BigDecimal>,
    status: String,
    due_on: Option<chrono::NaiveDate>,
    issued_at: Option<chrono::DateTime<chrono::Utc>>,
    cancelled_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct InvoiceDto {
    pub id: Uuid,
    pub fee_structure_id: Option<Uuid>,
    pub invoice_no: String,
    pub student_profile_id: Uuid,
    pub academic_year_id: Option<Uuid>,
    pub total: BigDecimal,
    pub discount_total: BigDecimal,
    pub tax_total: BigDecimal,
    pub payable: BigDecimal,
    pub paid: BigDecimal,
    pub balance: BigDecimal,
    pub status: String,
    pub due_on: Option<chrono::NaiveDate>,
    pub issued_at: Option<chrono::DateTime<chrono::Utc>>,
    pub cancelled_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<InvoiceRow> for InvoiceDto {
    fn from(r: InvoiceRow) -> Self {
        Self {
            id: r.id,
            fee_structure_id: r.fee_structure_id,
            invoice_no: r.invoice_no,
            student_profile_id: r.student_profile_id,
            academic_year_id: r.academic_year_id,
            total: r.total,
            discount_total: r.discount_total,
            tax_total: r.tax_total,
            payable: r.payable,
            paid: r.paid,
            balance: r.balance.unwrap_or_else(zero),
            status: r.status,
            due_on: r.due_on,
            issued_at: r.issued_at,
            cancelled_at: r.cancelled_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const INVOICE_COLS: &str = "id, fee_structure_id, invoice_no, student_profile_id, \
    academic_year_id, total, discount_total, tax_total, payable, paid, balance, \
    status, due_on, issued_at, cancelled_at, created_at, updated_at";

#[derive(Debug, sqlx::FromRow, Serialize, Clone)]
pub struct InvoiceLineDto {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub component_name: String,
    pub amount: BigDecimal,
    pub discount: BigDecimal,
}

#[derive(Debug, sqlx::FromRow, Serialize, Clone)]
pub struct PaymentDto {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub receipt_no: String,
    pub amount: BigDecimal,
    pub method: String,
    pub reference: Option<String>,
    pub received_by: Option<Uuid>,
    pub received_at: chrono::DateTime<chrono::Utc>,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct InvoiceDetailDto {
    pub invoice: InvoiceDto,
    pub lines: Vec<InvoiceLineDto>,
    pub payments: Vec<PaymentDto>,
}

#[derive(Debug, Deserialize)]
pub struct GenerateInvoices {
    pub fee_structure_id: Uuid,
    /// Explicit roster. When empty, students resolve from `batch_id` or
    /// (`program_id` + `academic_year_id`) instead — active profiles only.
    #[serde(default)]
    pub student_profile_ids: Vec<Uuid>,
    #[serde(default)]
    pub batch_id: Option<Uuid>,
    #[serde(default)]
    pub program_id: Option<Uuid>,
    #[serde(default)]
    pub academic_year_id: Option<Uuid>,
    #[serde(default)]
    pub due_on: Option<chrono::NaiveDate>,
    /// Reusable concessions/scholarships (`/v1/fee-discounts`) to apply to
    /// every invoice in this run. Must be active and belong to the tenant.
    #[serde(default)]
    pub discount_ids: Vec<Uuid>,
    /// Default false: invoices are issued immediately. Pass true to keep drafts.
    #[serde(default)]
    pub draft: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct GeneratedInvoice {
    pub student_profile_id: Uuid,
    pub invoice_id: Uuid,
    pub created: bool,
}

#[derive(Debug, Serialize)]
pub struct GenerateResult {
    pub created: i64,
    pub existing: i64,
    pub invoices: Vec<GeneratedInvoice>,
}

const MAX_DISCOUNTS_PER_RUN: usize = 20;

/// Load the concessions named by a generate request. Every id must resolve to
/// an ACTIVE discount owned by the caller's tenant — a silently-dropped
/// scholarship would over-bill the student.
async fn load_run_discounts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    ids: &[Uuid],
) -> Result<Vec<FeeDiscountRow>, ApiError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = ids.to_vec();
    ids.sort();
    ids.dedup();
    if ids.len() > MAX_DISCOUNTS_PER_RUN {
        return Err(ApiError::Validation("too_many_discounts_max_20".into()));
    }
    let rows: Vec<FeeDiscountRow> = sqlx::query_as(
        "SELECT id, name, kind, value, scholarship, criteria, active, \
                created_at, updated_at \
           FROM fee_discounts \
          WHERE tenant_id = $1 AND id = ANY($2) AND active \
          ORDER BY created_at ASC, id ASC",
    )
    .bind(tenant)
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if rows.len() != ids.len() {
        return Err(ApiError::Validation("unknown_or_inactive_discount".into()));
    }
    Ok(rows)
}

/// Concession granted by each discount against a gross `total`, in load order.
///
/// `percent` takes its share of the gross; `fixed` takes its face value. Both
/// are clamped against what is left, so a stack of concessions can bring the
/// payable to zero but never below it. Rounded to paise so the header and the
/// snapshot lines reconcile exactly.
fn allocate_discounts(total: &BigDecimal, discounts: &[FeeDiscountRow]) -> Vec<BigDecimal> {
    let hundred = BigDecimal::from(100);
    let mut applied = zero();
    let mut out = Vec::with_capacity(discounts.len());
    for d in discounts {
        let remaining = (total - &applied).round(2);
        if remaining <= zero() {
            out.push(zero());
            continue;
        }
        let raw = if d.kind == "percent" {
            (total * &d.value / &hundred).round(2)
        } else {
            d.value.round(2)
        };
        let amount = if raw > remaining { remaining } else { raw };
        applied += &amount;
        out.push(amount);
    }
    out
}

/// Spread an invoice-level concession across the component snapshot in
/// component order: each line absorbs as much as it can until the concession
/// is used up. The returned figures sum to exactly `discount_total` and no
/// line exceeds its own amount, so `invoice_lines.discount` always reconciles
/// with `invoices.discount_total` and both satisfy their `>= 0` CHECKs.
fn spread_discount(amounts: &[BigDecimal], discount_total: &BigDecimal) -> Vec<BigDecimal> {
    let mut remaining = discount_total.clone();
    let mut out = Vec::with_capacity(amounts.len());
    for amount in amounts {
        if remaining <= zero() {
            out.push(zero());
            continue;
        }
        let take = if *amount < remaining {
            amount.clone()
        } else {
            remaining.clone()
        };
        remaining -= &take;
        out.push(take);
    }
    out
}

/// Bulk-issue invoices for one fee structure across many students. Idempotent:
/// UNIQUE (tenant_id, student_profile_id, fee_structure_id) means re-running
/// the same generate returns the existing rows instead of double-billing.
async fn generate_invoices(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<GenerateInvoices>,
) -> Result<Json<GenerateResult>, ApiError> {
    let tenant = require_finance(&ctx)?;
    if body.student_profile_ids.len() > 500 {
        return Err(ApiError::Validation("too_many_students_max_500".into()));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ensure_structure(&mut tx, tenant, body.fee_structure_id).await?;
    // Default the invoice year from the structure when the caller omits it.
    let struct_year: Option<Uuid> = sqlx::query_scalar(
        "SELECT academic_year_id FROM fee_structures WHERE id = $1 AND tenant_id = $2",
    )
    .bind(body.fee_structure_id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let academic_year_id = body.academic_year_id.or(struct_year);

    // Resolve the roster: explicit ids (tenant-validated) win, then batch
    // scope, then program+year scope. Only active profiles auto-resolve.
    let mut students: Vec<Uuid> = if !body.student_profile_ids.is_empty() {
        let mut ids = body.student_profile_ids.clone();
        ids.sort();
        ids.dedup();
        let valid: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM student_profiles WHERE tenant_id = $1 AND id = ANY($2)",
        )
        .bind(tenant)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        if valid.len() != ids.len() {
            return Err(ApiError::BadRequest("unknown_student_profile".into()));
        }
        valid
    } else if let Some(batch) = body.batch_id {
        sqlx::query_scalar(
            "SELECT id FROM student_profiles \
              WHERE tenant_id = $1 AND batch_id = $2 AND status = 'active' \
              ORDER BY id",
        )
        .bind(tenant)
        .bind(batch)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    } else if let (Some(program), Some(year)) = (body.program_id, academic_year_id) {
        sqlx::query_scalar(
            "SELECT id FROM student_profiles \
              WHERE tenant_id = $1 AND program_id = $2 AND academic_year_id = $3 \
                AND status = 'active' \
              ORDER BY id",
        )
        .bind(tenant)
        .bind(program)
        .bind(year)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    } else {
        return Err(ApiError::Validation(
            "student_scope_required: student_profile_ids, batch_id, or program_id+academic_year_id"
                .into(),
        ));
    };
    if students.is_empty() {
        return Err(ApiError::Validation("no_active_students_in_scope".into()));
    }
    if students.len() > 500 {
        return Err(ApiError::Validation("too_many_students_max_500".into()));
    }
    students.sort();
    students.dedup();

    // Snapshot the structure's components once; every invoice copies them.
    let comps: Vec<FeeComponentRow> = sqlx::query_as(
        "SELECT id, fee_structure_id, name, amount, due_on, sort_order, \
                refundable, created_at, updated_at \
           FROM fee_components \
          WHERE fee_structure_id = $1 AND tenant_id = $2 \
          ORDER BY sort_order ASC, created_at ASC, id ASC",
    )
    .bind(body.fee_structure_id)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if comps.is_empty() {
        return Err(ApiError::Validation("structure_has_no_components".into()));
    }
    let total: BigDecimal = comps.iter().map(|c| c.amount.clone()).sum();
    // Concessions resolve once: the same structure and the same discount set
    // apply to every student in the run.
    let discounts = load_run_discounts(&mut tx, tenant, &body.discount_ids).await?;
    let shares = allocate_discounts(&total, &discounts);
    let discount_total: BigDecimal = shares.iter().cloned().sum::<BigDecimal>().round(2);
    let payable = (&total - &discount_total).round(2);
    let comp_amounts: Vec<BigDecimal> = comps.iter().map(|c| c.amount.clone()).collect();
    let line_discounts = spread_discount(&comp_amounts, &discount_total);
    let issue = !body.draft.unwrap_or(false);
    let now = chrono::Utc::now();

    let mut out = Vec::with_capacity(students.len());
    let mut created = 0_i64;
    let mut existing = 0_i64;
    for student in &students {
        // Retry on the (astronomically unlikely) invoice_no collision AND on
        // the idempotent-path race: under READ COMMITTED a concurrent
        // generate's uncommitted winner is invisible, so a re-SELECT that
        // finds nothing must retry the INSERT (which blocks on the winner's
        // speculative unique lock) instead of 500ing.
        let mut invoice_id: Option<(Uuid, bool)> = None;
        for _ in 0..5 {
            let no = gen_invoice_no();
            let attempt: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO invoices \
                    (tenant_id, fee_structure_id, invoice_no, student_profile_id, \
                     academic_year_id, total, discount_total, tax_total, payable, \
                     paid, status, due_on, issued_at) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,0,$8,0,$9,$10,$11) \
                 ON CONFLICT (tenant_id, student_profile_id, fee_structure_id) \
                 DO NOTHING RETURNING id",
            )
            .bind(tenant)
            .bind(body.fee_structure_id)
            .bind(&no)
            .bind(student)
            .bind(academic_year_id)
            .bind(&total)
            .bind(&discount_total)
            .bind(&payable)
            .bind(if issue { "issued" } else { "draft" })
            .bind(body.due_on)
            .bind(if issue { Some(now) } else { None })
            .fetch_optional(&mut *tx)
            .await;
            match attempt {
                Ok(Some(id)) => {
                    invoice_id = Some((id, true));
                    break;
                }
                Ok(None) => {
                    // Conflict: the idempotent path — fetch the existing row
                    // WITH tenant filter and FOR UPDATE so the committed
                    // winner is locked and counted as existing (200,
                    // existing+=1). If the winner is still in-flight and
                    // invisible, fall through to retry the INSERT above,
                    // which blocks until the winner commits and then
                    // re-observes it.
                    let existing: Option<Uuid> = sqlx::query_scalar(
                        "SELECT id FROM invoices \
                          WHERE tenant_id = $1 AND student_profile_id = $2 \
                            AND fee_structure_id = $3 FOR UPDATE",
                    )
                    .bind(tenant)
                    .bind(student)
                    .bind(body.fee_structure_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
                    if let Some(id) = existing {
                        invoice_id = Some((id, false));
                        break;
                    }
                    continue;
                }
                Err(e) if is_unique_violation_on(&e, "invoices_tenant_id_invoice_no_key") => {
                    continue;
                }
                Err(e) => return Err(integrity_err(e, "already_exists")),
            }
        }
        let (id, was_created) =
            invoice_id.ok_or_else(|| ApiError::Internal("invoice number collision".into()))?;
        if was_created {
            created += 1;
            for (c, line_discount) in comps.iter().zip(line_discounts.iter()) {
                sqlx::query(
                    "INSERT INTO invoice_lines \
                        (tenant_id, invoice_id, component_name, amount, discount) \
                     VALUES ($1,$2,$3,$4,$5)",
                )
                .bind(tenant)
                .bind(id)
                .bind(&c.name)
                .bind(&c.amount)
                .bind(line_discount)
                .execute(&mut *tx)
                .await
                .map_err(|e| integrity_err(e, "already_exists"))?;
            }
            // Audit trail for the concessions actually granted — this is what
            // makes the `delete_discount` in-use guard meaningful.
            for (d, amount) in discounts.iter().zip(shares.iter()) {
                if *amount <= zero() {
                    continue;
                }
                sqlx::query(
                    "INSERT INTO invoice_discounts \
                        (tenant_id, invoice_id, discount_id, amount) \
                     VALUES ($1,$2,$3,$4) \
                     ON CONFLICT (invoice_id, discount_id) DO NOTHING",
                )
                .bind(tenant)
                .bind(id)
                .bind(d.id)
                .bind(amount)
                .execute(&mut *tx)
                .await
                .map_err(|e| integrity_err(e, "already_exists"))?;
            }
        } else {
            existing += 1;
        }
        out.push(GeneratedInvoice {
            student_profile_id: *student,
            invoice_id: id,
            created: was_created,
        });
    }
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(GenerateResult {
        created,
        existing,
        invoices: out,
    }))
}

#[derive(Debug, Deserialize)]
pub struct InvoiceFilters {
    #[serde(default)]
    pub student_profile_id: Option<Uuid>,
    #[serde(default)]
    pub status: Option<String>,
    /// When true, only live invoices past their due date.
    #[serde(default)]
    pub overdue: Option<bool>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

async fn list_invoices(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<InvoiceFilters>,
) -> Result<Json<Vec<InvoiceDto>>, ApiError> {
    let tenant = require_finance(&ctx)?;
    if let Some(st) = q.status.as_deref() {
        if !matches!(
            st,
            "draft" | "issued" | "partial" | "paid" | "overdue" | "cancelled" | "refunded"
        ) {
            return Err(ApiError::Validation("unknown_status".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Static SQL with nullable bind params (no string-built queries): the
    // overdue predicate treats "past due" as live status + due_on < today.
    let rows: Vec<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices \
          WHERE tenant_id = $1 \
            AND ($2::uuid IS NULL OR student_profile_id = $2) \
            AND ($3::text IS NULL OR status = $3) \
            AND ($4::bool IS FALSE \
                 OR (status IN ('issued','partial','overdue') \
                     AND due_on IS NOT NULL AND due_on < CURRENT_DATE)) \
          ORDER BY created_at DESC, id DESC LIMIT $5 OFFSET $6"
    )))
    .bind(tenant)
    .bind(q.student_profile_id)
    .bind(q.status.clone())
    .bind(q.overdue.unwrap_or(false))
    .bind(clamp_limit(q.limit))
    .bind(clamp_offset(q.offset))
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(InvoiceDto::from).collect()))
}

async fn fetch_invoice_detail(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<InvoiceDetailDto>, ApiError> {
    let inv: Option<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices WHERE id = $1 AND tenant_id = $2"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let inv = match inv {
        Some(v) => v,
        None => return Ok(None),
    };
    let lines: Vec<InvoiceLineDto> = sqlx::query_as(
        "SELECT id, invoice_id, component_name, amount, discount \
           FROM invoice_lines WHERE invoice_id = $1 ORDER BY created_at ASC, id ASC",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let payments: Vec<PaymentDto> = sqlx::query_as(
        "SELECT id, invoice_id, receipt_no, amount, method, reference, \
                received_by, received_at, status \
           FROM payments WHERE invoice_id = $1 AND tenant_id = $2 \
          ORDER BY received_at DESC, id DESC",
    )
    .bind(id)
    .bind(tenant)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Some(InvoiceDetailDto {
        invoice: InvoiceDto::from(inv),
        lines,
        payments,
    }))
}

async fn get_invoice(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<InvoiceDetailDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let detail = fetch_invoice_detail(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize)]
pub struct PatchInvoice {
    /// Allowed transitions: draft->issued (issues), */cancelled for live
    /// invoices with no money on them. Paid/partial invoices must be refunded,
    /// never cancelled, so the ledger stays balanced.
    pub status: String,
}

async fn patch_invoice(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchInvoice>,
) -> Result<Json<InvoiceDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let want = body.status.trim().to_string();
    if !matches!(want.as_str(), "issued" | "cancelled") {
        return Err(ApiError::Validation(
            "status_must_be_issued_or_cancelled".into(),
        ));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cur: Option<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices \
          WHERE id = $1 AND tenant_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cur = cur.ok_or(ApiError::NotFound)?;
    match want.as_str() {
        "issued" => {
            if cur.status != "draft" {
                return Err(ApiError::Conflict("only_drafts_can_be_issued".into()));
            }
            let next: InvoiceRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "UPDATE invoices SET status = 'issued', issued_at = now(), \
                        updated_at = now() \
                  WHERE id = $1 AND tenant_id = $2 RETURNING {INVOICE_COLS}"
            )))
            .bind(id)
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
            tx.commit()
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            Ok(Json(InvoiceDto::from(next)))
        }
        "cancelled" => {
            if matches!(cur.status.as_str(), "cancelled" | "paid" | "refunded") {
                return Err(ApiError::Conflict("invoice_cannot_be_cancelled".into()));
            }
            if cur.paid > zero() {
                return Err(ApiError::Conflict(
                    "invoice_has_payments_refund_instead".into(),
                ));
            }
            let next: InvoiceRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "UPDATE invoices SET status = 'cancelled', cancelled_at = now(), \
                        updated_at = now() \
                  WHERE id = $1 AND tenant_id = $2 RETURNING {INVOICE_COLS}"
            )))
            .bind(id)
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
            tx.commit()
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            Ok(Json(InvoiceDto::from(next)))
        }
        _ => Err(ApiError::Internal("unexpected_invoice_status".into())),
    }
}

// ---------------------------------------------------------------------------
// Student ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct LedgerDto {
    pub student_profile_id: Uuid,
    pub invoices: Vec<InvoiceDto>,
    pub payments: Vec<PaymentDto>,
    pub total_billed: BigDecimal,
    pub total_paid: BigDecimal,
    pub balance_due: BigDecimal,
    pub overdue_amount: BigDecimal,
}

async fn student_ledger(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<LedgerDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let invoices: Vec<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices \
          WHERE tenant_id = $1 AND student_profile_id = $2 \
          ORDER BY created_at DESC, id DESC"
    )))
    .bind(tenant)
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let ids: Vec<Uuid> = invoices.iter().map(|r| r.id).collect();
    let payments: Vec<PaymentDto> = sqlx::query_as(
        "SELECT id, invoice_id, receipt_no, amount, method, reference, \
                received_by, received_at, status \
           FROM payments \
          WHERE tenant_id = $1 AND invoice_id = ANY($2) AND status = 'success' \
          ORDER BY received_at DESC, id DESC",
    )
    .bind(tenant)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let today = chrono::Utc::now().date_naive();
    let mut billed = zero();
    let mut paid = zero();
    let mut overdue = zero();
    for r in &invoices {
        if !matches!(r.status.as_str(), "cancelled" | "refunded") {
            billed += r.payable.clone();
            paid += r.paid.clone();
            if matches!(r.status.as_str(), "issued" | "partial" | "overdue")
                && r.due_on.is_some_and(|d| d < today)
            {
                let bal = r.balance.clone().unwrap_or_else(zero);
                if bal > zero() {
                    overdue += bal;
                }
            }
        }
    }
    let due = billed.clone() - paid.clone();
    Ok(Json(LedgerDto {
        student_profile_id: id,
        invoices: invoices.into_iter().map(InvoiceDto::from).collect(),
        payments,
        total_billed: billed,
        total_paid: paid,
        balance_due: due,
        overdue_amount: overdue,
    }))
}

// ---------------------------------------------------------------------------
// Payments (record offline payment, transactionally)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreatePayment {
    #[serde(deserialize_with = "de_money")]
    pub amount: BigDecimal,
    pub method: String,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub received_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize)]
pub struct PaymentResult {
    pub payment: PaymentDto,
    pub invoice: InvoiceDto,
}

async fn record_payment(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreatePayment>,
) -> Result<Json<PaymentResult>, ApiError> {
    let tenant = require_finance(&ctx)?;
    require_positive(&body.amount, "amount")?;
    let method = body.method.trim().to_string();
    if !matches!(
        method.as_str(),
        "cash" | "cheque" | "upi" | "card" | "netbanking" | "stripe" | "adjustment"
    ) {
        return Err(ApiError::Validation("unknown_payment_method".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let inv: Option<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices \
          WHERE id = $1 AND tenant_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let inv = inv.ok_or(ApiError::NotFound)?;
    if !matches!(inv.status.as_str(), "issued" | "partial" | "overdue") {
        return Err(ApiError::Conflict("invoice_not_payable".into()));
    }
    let balance = inv.payable.clone() - inv.paid.clone();
    if body.amount > balance {
        return Err(ApiError::Validation("amount_exceeds_balance".into()));
    }

    // Receipt numbers are random per row; retry on the rare collision.
    let mut payment: Option<PaymentDto> = None;
    for _ in 0..3 {
        let receipt = gen_receipt_no();
        let attempt: Result<PaymentDto, sqlx::Error> = sqlx::query_as(
            "INSERT INTO payments \
                (tenant_id, invoice_id, receipt_no, amount, method, reference, \
                 received_by, received_at, status) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,COALESCE($8, now()),'success') \
             RETURNING id, invoice_id, receipt_no, amount, method, reference, \
                       received_by, received_at, status",
        )
        .bind(tenant)
        .bind(id)
        .bind(&receipt)
        .bind(&body.amount)
        .bind(&method)
        .bind(body.reference.as_deref().map(str::trim))
        .bind(ctx.user_id)
        .bind(body.received_at)
        .fetch_one(&mut *tx)
        .await;
        match attempt {
            Ok(p) => {
                payment = Some(p);
                break;
            }
            Err(e) if is_unique_violation_on(&e, "payments_tenant_id_receipt_no_key") => continue,
            Err(e) => return Err(integrity_err(e, "already_exists")),
        }
    }
    let payment = payment.ok_or_else(|| ApiError::Internal("receipt collision".into()))?;

    let new_paid = inv.paid.clone() + body.amount.clone();
    let new_status = if new_paid >= inv.payable {
        "paid"
    } else {
        "partial"
    };
    let updated: InvoiceRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE invoices SET paid = $3, status = $4, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 RETURNING {INVOICE_COLS}"
    )))
    .bind(id)
    .bind(tenant)
    .bind(&new_paid)
    .bind(new_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(PaymentResult {
        payment,
        invoice: InvoiceDto::from(updated),
    }))
}

// ---------------------------------------------------------------------------
// Refunds
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreateRefund {
    #[serde(deserialize_with = "de_money")]
    pub amount: BigDecimal,
    pub reason: String,
}

#[derive(Debug, sqlx::FromRow, Serialize, Clone)]
pub struct RefundDto {
    pub id: Uuid,
    pub payment_id: Uuid,
    pub amount: BigDecimal,
    pub reason: String,
    pub approved_by: Option<Uuid>,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct RefundResult {
    pub refund: RefundDto,
    pub payment: PaymentDto,
    pub invoice: InvoiceDto,
}

async fn refund_payment(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateRefund>,
) -> Result<Json<RefundResult>, ApiError> {
    let tenant = require_finance(&ctx)?;
    require_positive(&body.amount, "amount")?;
    let reason = non_empty(&body.reason, "reason", 1000)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let pay: Option<PaymentDto> = sqlx::query_as(
        "SELECT id, invoice_id, receipt_no, amount, method, reference, \
                received_by, received_at, status \
           FROM payments WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let pay = pay.ok_or(ApiError::NotFound)?;
    if pay.status != "success" {
        return Err(ApiError::Conflict("payment_not_refundable".into()));
    }
    // Lock existing refund rows for this payment BEFORE summing, so two
    // concurrent refunds serialize on the same predicate and cannot both
    // observe the same SUM and jointly over-refund under READ COMMITTED.
    let _refund_lock: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM refunds WHERE payment_id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let already: Option<BigDecimal> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM refunds \
          WHERE payment_id = $1 AND tenant_id = $2 AND status IN ('approved','completed')",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let remaining = pay.amount.clone() - already.unwrap_or_else(zero);
    if body.amount > remaining {
        return Err(ApiError::Validation("refund_exceeds_remaining".into()));
    }

    let refund: RefundDto = sqlx::query_as(
        "INSERT INTO refunds \
            (tenant_id, payment_id, amount, reason, approved_by, status) \
         VALUES ($1,$2,$3,$4,$5,'approved') \
         RETURNING id, payment_id, amount, reason, approved_by, status, created_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(&body.amount)
    .bind(&reason)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;

    let fully_refunded = body.amount >= remaining;
    let pay_status = if fully_refunded {
        "refunded"
    } else {
        "success"
    };
    let pay: PaymentDto = sqlx::query_as(
        "UPDATE payments SET status = $3, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 \
         RETURNING id, invoice_id, receipt_no, amount, method, reference, \
                   received_by, received_at, status",
    )
    .bind(id)
    .bind(tenant)
    .bind(pay_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Walk the invoice's paid total back; a fully-paid invoice reopens.
    let inv: Option<InvoiceRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLS} FROM invoices \
          WHERE id = $1 AND tenant_id = $2 FOR UPDATE"
    )))
    .bind(pay.invoice_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let inv = inv.ok_or(ApiError::NotFound)?;
    let mut new_paid = inv.paid.clone() - body.amount.clone();
    if new_paid < zero() {
        new_paid = zero();
    }
    let new_status: &str = if new_paid <= zero() {
        "issued"
    } else if new_paid >= inv.payable {
        "paid"
    } else {
        "partial"
    };
    let inv: InvoiceRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE invoices SET paid = $3, status = $4, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 RETURNING {INVOICE_COLS}"
    )))
    .bind(pay.invoice_id)
    .bind(tenant)
    .bind(&new_paid)
    .bind(new_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(RefundResult {
        refund,
        payment: pay,
        invoice: InvoiceDto::from(inv),
    }))
}

// ---------------------------------------------------------------------------
// Expenses
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct ExpenseRow {
    id: Uuid,
    campus_id: Option<Uuid>,
    head: String,
    amount: BigDecimal,
    spent_on: chrono::NaiveDate,
    vendor: Option<String>,
    bill_no: Option<String>,
    approved_by: Option<Uuid>,
    notes: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct ExpenseDto {
    pub id: Uuid,
    pub campus_id: Option<Uuid>,
    pub head: String,
    pub amount: BigDecimal,
    pub spent_on: chrono::NaiveDate,
    pub vendor: Option<String>,
    pub bill_no: Option<String>,
    pub approved_by: Option<Uuid>,
    pub notes: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<ExpenseRow> for ExpenseDto {
    fn from(r: ExpenseRow) -> Self {
        Self {
            id: r.id,
            campus_id: r.campus_id,
            head: r.head,
            amount: r.amount,
            spent_on: r.spent_on,
            vendor: r.vendor,
            bill_no: r.bill_no,
            approved_by: r.approved_by,
            notes: r.notes,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateExpense {
    pub head: String,
    #[serde(deserialize_with = "de_money")]
    pub amount: BigDecimal,
    pub spent_on: chrono::NaiveDate,
    #[serde(default)]
    pub campus_id: Option<Uuid>,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub bill_no: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExpenseFilters {
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub from: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub to: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

async fn list_expenses(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ExpenseFilters>,
) -> Result<Json<Vec<ExpenseDto>>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<ExpenseRow> = sqlx::query_as(
        "SELECT id, campus_id, head, amount, spent_on, vendor, bill_no, \
                approved_by, notes, created_at \
           FROM expenses \
          WHERE tenant_id = $1 \
            AND ($2::text IS NULL OR head = $2) \
            AND ($3::date IS NULL OR spent_on >= $3) \
            AND ($4::date IS NULL OR spent_on <= $4) \
          ORDER BY spent_on DESC, created_at DESC, id DESC LIMIT $5 OFFSET $6",
    )
    .bind(tenant)
    .bind(q.head.clone())
    .bind(q.from)
    .bind(q.to)
    .bind(clamp_limit(q.limit))
    .bind(clamp_offset(q.offset))
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(rows.into_iter().map(ExpenseDto::from).collect()))
}

async fn create_expense(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateExpense>,
) -> Result<Json<ExpenseDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let head = non_empty(&body.head, "head", 120)?;
    require_non_negative(&body.amount, "amount")?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let row: ExpenseRow = sqlx::query_as(
        "INSERT INTO expenses \
            (tenant_id, campus_id, head, amount, spent_on, vendor, bill_no, \
             approved_by, notes) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) \
         RETURNING id, campus_id, head, amount, spent_on, vendor, bill_no, \
                   approved_by, notes, created_at",
    )
    .bind(tenant)
    .bind(body.campus_id)
    .bind(&head)
    .bind(&body.amount)
    .bind(body.spent_on)
    .bind(body.vendor.as_deref().map(str::trim))
    .bind(body.bill_no.as_deref().map(str::trim))
    .bind(ctx.user_id)
    .bind(body.notes.as_deref().map(str::trim))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(ExpenseDto::from(row)))
}

async fn delete_expense(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_finance(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let res = sqlx::query("DELETE FROM expenses WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Finance summary (aggregate SQL)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct SummaryQuery {
    #[serde(default)]
    pub from: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub to: Option<chrono::NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct MonthBucket {
    pub month: String,
    pub collected: BigDecimal,
    pub expenses: BigDecimal,
}

#[derive(Debug, Serialize)]
pub struct FinanceSummaryDto {
    pub collected: BigDecimal,
    pub due: BigDecimal,
    pub overdue: BigDecimal,
    pub expenses: BigDecimal,
    pub by_month: Vec<MonthBucket>,
}

async fn finance_summary(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<SummaryQuery>,
) -> Result<Json<FinanceSummaryDto>, ApiError> {
    let tenant = require_finance(&ctx)?;
    let from_start = q.from.map(day_start).transpose()?;
    let to_end = q.to.map(day_end).transpose()?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Lifetime fee position (all live invoices, regardless of window).
    let (due, overdue): (Option<BigDecimal>, Option<BigDecimal>) = sqlx::query_as(
        "SELECT COALESCE(SUM(balance), 0), \
                COALESCE(SUM(CASE WHEN due_on IS NOT NULL AND due_on < CURRENT_DATE \
                                   THEN balance ELSE 0 END), 0) \
           FROM invoices \
          WHERE tenant_id = $1 AND status IN ('issued','partial','overdue')",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Windowed cash in, NET of refunds. `refund_payment` leaves a partially
    // refunded payment at status 'success' with its original amount, so the
    // gross alone over-reports collections and disagrees with the ledger,
    // which reads the decremented `invoices.paid`. 'refunded' payments are
    // kept in the gross so their refund rows have something to subtract from
    // — otherwise a full refund would be removed twice.
    let gross: Option<BigDecimal> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM payments \
          WHERE tenant_id = $1 AND status IN ('success','refunded') \
            AND ($2::timestamptz IS NULL OR received_at >= $2) \
            AND ($3::timestamptz IS NULL OR received_at <= $3)",
    )
    .bind(tenant)
    .bind(from_start)
    .bind(to_end)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Refunds are attributed to the month the money came IN, so a bucket is
    // always `receipts - refunds against those receipts`.
    let refunded: Option<BigDecimal> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(r.amount), 0) FROM refunds r \
           JOIN payments p ON p.id = r.payment_id AND p.tenant_id = r.tenant_id \
          WHERE r.tenant_id = $1 AND r.status IN ('approved','completed') \
            AND ($2::timestamptz IS NULL OR p.received_at >= $2) \
            AND ($3::timestamptz IS NULL OR p.received_at <= $3)",
    )
    .bind(tenant)
    .bind(from_start)
    .bind(to_end)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    let collected = gross.unwrap_or_else(zero) - refunded.unwrap_or_else(zero);

    let spent: Option<BigDecimal> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM expenses \
          WHERE tenant_id = $1 \
            AND ($2::date IS NULL OR spent_on >= $2) \
            AND ($3::date IS NULL OR spent_on <= $3)",
    )
    .bind(tenant)
    .bind(q.from)
    .bind(q.to)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    // Monthly buckets merged in Rust (three small grouped queries).
    let coll_rows: Vec<(String, BigDecimal)> = sqlx::query_as(
        "SELECT to_char(date_trunc('month', received_at), 'YYYY-MM'), \
                COALESCE(SUM(amount), 0) \
           FROM payments \
          WHERE tenant_id = $1 AND status IN ('success','refunded') \
            AND ($2::timestamptz IS NULL OR received_at >= $2) \
            AND ($3::timestamptz IS NULL OR received_at <= $3) \
          GROUP BY 1 ORDER BY 1",
    )
    .bind(tenant)
    .bind(from_start)
    .bind(to_end)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    let refund_rows: Vec<(String, BigDecimal)> = sqlx::query_as(
        "SELECT to_char(date_trunc('month', p.received_at), 'YYYY-MM'), \
                COALESCE(SUM(r.amount), 0) \
           FROM refunds r \
           JOIN payments p ON p.id = r.payment_id AND p.tenant_id = r.tenant_id \
          WHERE r.tenant_id = $1 AND r.status IN ('approved','completed') \
            AND ($2::timestamptz IS NULL OR p.received_at >= $2) \
            AND ($3::timestamptz IS NULL OR p.received_at <= $3) \
          GROUP BY 1 ORDER BY 1",
    )
    .bind(tenant)
    .bind(from_start)
    .bind(to_end)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    let exp_rows: Vec<(String, BigDecimal)> = sqlx::query_as(
        "SELECT to_char(date_trunc('month', spent_on::timestamptz), 'YYYY-MM'), \
                COALESCE(SUM(amount), 0) \
           FROM expenses \
          WHERE tenant_id = $1 \
            AND ($2::date IS NULL OR spent_on >= $2) \
            AND ($3::date IS NULL OR spent_on <= $3) \
          GROUP BY 1 ORDER BY 1",
    )
    .bind(tenant)
    .bind(q.from)
    .bind(q.to)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut months: BTreeMap<String, (BigDecimal, BigDecimal)> = BTreeMap::new();
    for (m, v) in coll_rows {
        months.entry(m).or_insert_with(|| (zero(), zero())).0 = v;
    }
    for (m, v) in refund_rows {
        months.entry(m).or_insert_with(|| (zero(), zero())).0 -= v;
    }
    for (m, v) in exp_rows {
        months.entry(m).or_insert_with(|| (zero(), zero())).1 = v;
    }
    Ok(Json(FinanceSummaryDto {
        collected,
        due: due.unwrap_or_else(zero),
        overdue: overdue.unwrap_or_else(zero),
        expenses: spent.unwrap_or_else(zero),
        by_month: months
            .into_iter()
            .map(|(month, (collected, expenses))| MonthBucket {
                month,
                collected,
                expenses,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        allocate_discounts, clamp_limit, clamp_offset, gen_invoice_no, gen_receipt_no,
        require_in_range, spread_discount, validate_discount, FeeDiscountRow,
    };
    use sqlx::types::BigDecimal;
    use std::str::FromStr;

    fn money(v: &str) -> BigDecimal {
        BigDecimal::from_str(v).expect("test literal is a valid decimal")
    }

    fn discount(kind: &str, value: &str) -> FeeDiscountRow {
        let now = chrono::Utc::now();
        FeeDiscountRow {
            id: uuid::Uuid::new_v4(),
            name: "test".to_string(),
            kind: kind.to_string(),
            value: money(value),
            scholarship: false,
            criteria: serde_json::Value::Null,
            active: true,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn percent_and_fixed_discounts_apply_to_the_gross_total() {
        let total = money("10000.00");
        let applied = allocate_discounts(
            &total,
            &[discount("percent", "10"), discount("fixed", "250.50")],
        );
        assert_eq!(applied[0], money("1000.00"));
        assert_eq!(applied[1], money("250.50"));
    }

    #[test]
    fn stacked_discounts_never_exceed_the_total() {
        let total = money("100.00");
        let shares = allocate_discounts(
            &total,
            &[
                discount("fixed", "80.00"),
                discount("fixed", "50.00"),
                discount("percent", "100"),
            ],
        );
        assert_eq!(shares[0], money("80.00"));
        assert_eq!(shares[1], money("20.00"));
        assert_eq!(shares[2], money("0"));
        let applied: BigDecimal = shares.iter().cloned().sum();
        assert_eq!(applied, total);
    }

    #[test]
    fn line_discounts_sum_to_the_invoice_discount_total() {
        let amounts = vec![money("60.00"), money("40.00"), money("25.00")];
        let discount_total = money("70.00");
        let lines = spread_discount(&amounts, &discount_total);
        assert_eq!(lines[0], money("60.00"));
        assert_eq!(lines[1], money("10.00"));
        assert_eq!(lines[2], money("0"));
        let spread: BigDecimal = lines.iter().cloned().sum();
        assert_eq!(spread, discount_total);
        for (line, amount) in lines.iter().zip(amounts.iter()) {
            assert!(line <= amount, "a line discount may not exceed its amount");
        }
    }

    #[test]
    fn no_discount_leaves_every_line_at_zero() {
        let amounts = vec![money("60.00"), money("40.00")];
        let zero = BigDecimal::from(0);
        let lines = spread_discount(&amounts, &zero);
        assert!(lines.iter().all(|l| *l == zero));
        assert_eq!(lines.len(), amounts.len());
    }

    #[test]
    fn money_beyond_numeric_12_2_is_a_validation_error() {
        assert!(require_in_range(&money("9999999999.99"), "amount").is_ok());
        assert!(require_in_range(&money("-9999999999.99"), "amount").is_ok());
        assert!(require_in_range(&money("10000000000.00"), "amount").is_err());
        assert!(require_in_range(&money("-10000000000.00"), "amount").is_err());
        assert!(require_in_range(&money("0"), "amount").is_ok());
    }

    #[test]
    fn pagination_clamps_to_bounds() {
        assert_eq!(clamp_limit(None), 20);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(9999)), 100);
        assert_eq!(clamp_offset(None), 0);
        assert_eq!(clamp_offset(Some(-5)), 0);
    }

    #[test]
    fn generated_numbers_carry_required_prefixes() {
        assert!(gen_invoice_no().starts_with("INV-"));
        assert!(gen_receipt_no().starts_with("RCP-"));
        assert_ne!(gen_invoice_no(), gen_invoice_no());
    }

    #[test]
    fn discount_validation_rejects_bad_kinds_and_over_100_percent() {
        assert!(validate_discount("percent", &BigDecimal::from(50)).is_ok());
        assert!(validate_discount("bogus", &BigDecimal::from(10)).is_err());
        assert!(validate_discount("percent", &BigDecimal::from(101)).is_err());
        assert!(validate_discount("fixed", &BigDecimal::from_str("2500.75").unwrap()).is_ok());
        assert!(validate_discount("fixed", &BigDecimal::from(-1)).is_err());
    }
}
