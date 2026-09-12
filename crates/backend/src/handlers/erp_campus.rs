//! Phase 5 — campus services: library, transport, hostel, inventory.
//!
//! Day-to-day operations for large orgs, all tenant-scoped under RLS via
//! `db::begin_with_context` (same model as `handlers::announcements`):
//!   * library — book catalog + loans with an availability counter that is
//!     decremented/incremented inside the issue/return transaction. Loan
//!     status is stored as `issued`/`returned` only; `overdue` is derived at
//!     read time from `due_on`, so nothing has to sweep the table.
//!   * transport — vehicles, routes (JSON stops), per-student assignments.
//!   * hostel — blocks + allocations with partial-unique guards (one active
//!     occupant per bed, one active bed per student) enforced in the DB.
//!   * inventory — item stock counters + an immutable txn ledger; every `out`
//!     / negative `adjust` is guarded so `qty_on_hand` never goes negative.
//!
//! Routes:
//!   * GET/POST /v1/library-books, GET/PATCH/DELETE /v1/library-books/{id}
//!   * GET/POST /v1/library-loans, GET /v1/library-loans/{id},
//!     POST /v1/library-loans/{id}/return
//!   * GET/POST /v1/vehicles, GET/PATCH/DELETE /v1/vehicles/{id}
//!   * GET/POST /v1/transport-routes, GET/PATCH/DELETE /v1/transport-routes/{id}
//!   * GET/POST /v1/transport-routes/{id}/assignments,
//!     DELETE /v1/transport-routes/{id}/assignments/{student_id}
//!   * GET/POST /v1/hostel-blocks, GET/PATCH/DELETE /v1/hostel-blocks/{id}
//!   * GET/POST /v1/hostel-allocations, GET/PATCH/DELETE /v1/hostel-allocations/{id}
//!   * GET/POST /v1/inventory-items, GET/PATCH /v1/inventory-items/{id},
//!     GET/POST /v1/inventory-items/{id}/transactions
//!
//! Reads are open to any tenant member; writes need `Teach`/`Grade` (teachers,
//! TAs) or `OrganizationManage`. Loan issue/return and stock movements run in a
//! single `SELECT … FOR UPDATE` transaction so concurrent checkouts cannot
//! over-issue the last copy or drive stock negative.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::types::BigDecimal;
use std::collections::HashMap;
use std::str::FromStr;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/library-books",
            routing::get(list_books).post(create_book),
        )
        .route(
            "/v1/library-books/{id}",
            routing::get(get_book).patch(patch_book).delete(delete_book),
        )
        .route(
            "/v1/library-loans",
            routing::get(list_loans).post(issue_loan),
        )
        .route("/v1/library-loans/{id}", routing::get(get_loan))
        .route("/v1/library-loans/{id}/return", routing::post(return_loan))
        .route(
            "/v1/vehicles",
            routing::get(list_vehicles).post(create_vehicle),
        )
        .route(
            "/v1/vehicles/{id}",
            routing::get(get_vehicle)
                .patch(patch_vehicle)
                .delete(delete_vehicle),
        )
        .route(
            "/v1/transport-routes",
            routing::get(list_routes).post(create_route),
        )
        .route(
            "/v1/transport-routes/{id}",
            routing::get(get_route)
                .patch(patch_route)
                .delete(delete_route),
        )
        .route(
            "/v1/transport-routes/{id}/assignments",
            routing::get(list_assignments).post(create_assignment),
        )
        .route(
            "/v1/transport-routes/{id}/assignments/{student_id}",
            routing::delete(delete_assignment),
        )
        .route(
            "/v1/hostel-blocks",
            routing::get(list_blocks).post(create_block),
        )
        .route(
            "/v1/hostel-blocks/{id}",
            routing::get(get_block)
                .patch(patch_block)
                .delete(delete_block),
        )
        .route(
            "/v1/hostel-allocations",
            routing::get(list_allocations).post(create_allocation),
        )
        .route(
            "/v1/hostel-allocations/{id}",
            routing::get(get_allocation)
                .patch(patch_allocation)
                .delete(delete_allocation),
        )
        .route(
            "/v1/inventory-items",
            routing::get(list_items).post(create_item),
        )
        .route(
            "/v1/inventory-items/{id}",
            routing::get(get_item).patch(patch_item),
        )
        .route(
            "/v1/inventory-items/{id}/transactions",
            routing::get(list_txns).post(create_txn),
        )
}

// --- shared helpers ---

fn require_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

fn require_staff_write(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_grade() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn require_teacher(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_manage_organization() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(
        e,
        sqlx::Error::Database(dbe) if dbe.code().as_deref() == Some("23505")
    )
}

fn is_fk_violation(e: &sqlx::Error) -> bool {
    matches!(
        e,
        sqlx::Error::Database(dbe) if dbe.code().as_deref() == Some("23503")
    )
}

fn unique_on(e: &sqlx::Error, fragment: &str) -> bool {
    match e {
        sqlx::Error::Database(dbe) => {
            dbe.code().as_deref() == Some("23505")
                && dbe.constraint().is_some_and(|c| c.contains(fragment))
        }
        _ => false,
    }
}

fn integrity_err(e: sqlx::Error, conflict_code: &str) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict(conflict_code.into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

fn bd_to_f64(v: &BigDecimal) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0)
}

fn f64_to_bd(v: f64) -> Result<BigDecimal, ApiError> {
    if !v.is_finite() {
        return Err(ApiError::Validation("numeric_not_finite".into()));
    }
    BigDecimal::from_str(&v.to_string()).map_err(|_| ApiError::Validation("numeric_invalid".into()))
}

#[derive(Deserialize, Default)]
struct PageQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    q: Option<String>,
}

fn page(q: &PageQuery) -> (i64, i64) {
    (
        q.limit.unwrap_or(50).clamp(1, 100),
        q.offset.unwrap_or(0).max(0),
    )
}

fn check_len(v: &str, max: usize, code: &str) -> Result<(), ApiError> {
    if v.chars().count() > max {
        return Err(ApiError::Validation(code.into()));
    }
    Ok(())
}

/// Reject a `student_profile_id` that is not a student profile of this tenant.
///
/// `library_loans`, `transport_assignments` and `hostel_allocations` all store
/// `student_profile_id` as a bare UUID with *no* foreign key (see migration
/// 20260911000005), so nothing under this check validates it: any UUID at all
/// used to be accepted, including another tenant's profile, which then holds a
/// slot in this tenant's partial unique indexes and renders as a blank row
/// forever. Do not drop this probe expecting referential integrity to catch it.
async fn require_tenant_student(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<(), ApiError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM student_profiles WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
    if found.is_none() {
        return Err(ApiError::Validation("student_not_found".into()));
    }
    Ok(())
}

/// `require_tenant_student` for `staff_profiles` — `library_loans` stores
/// `staff_profile_id` as a bare UUID too, with the same absent FK.
async fn require_tenant_staff(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<(), ApiError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM staff_profiles WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
    if found.is_none() {
        return Err(ApiError::Validation("staff_not_found".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct BookRow {
    id: Uuid,
    tenant_id: Uuid,
    isbn: Option<String>,
    title: String,
    author: String,
    category: String,
    copies_total: i32,
    copies_available: i32,
    shelf: String,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct BookDto {
    id: Uuid,
    isbn: Option<String>,
    title: String,
    author: String,
    category: String,
    copies_total: i32,
    copies_available: i32,
    shelf: String,
    active: bool,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<BookRow> for BookDto {
    fn from(r: BookRow) -> Self {
        Self {
            id: r.id,
            isbn: r.isbn,
            title: r.title,
            author: r.author,
            category: r.category,
            copies_total: r.copies_total,
            copies_available: r.copies_available,
            shelf: r.shelf,
            active: r.active,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct CreateBook {
    title: String,
    #[serde(default)]
    isbn: Option<String>,
    #[serde(default)]
    author: String,
    #[serde(default = "default_category")]
    category: String,
    copies_total: i32,
    #[serde(default)]
    shelf: String,
}

fn default_category() -> String {
    "general".into()
}

#[derive(Deserialize, Default)]
struct PatchBook {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    isbn: Option<Option<String>>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    copies_total: Option<i32>,
    #[serde(default)]
    shelf: Option<String>,
    #[serde(default)]
    active: Option<bool>,
}

async fn list_books(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<BookDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let like = q.q.as_deref().map(|v| format!("%{v}%"));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<BookRow> = sqlx::query_as(
        "SELECT id, tenant_id, isbn, title, author, category, copies_total, \
                 copies_available, shelf, active, created_at, updated_at \
           FROM library_books WHERE tenant_id = $1 \
           AND ($3::text IS NULL OR title ILIKE $3::text OR author ILIKE $3::text) \
           ORDER BY title ASC LIMIT $2 OFFSET $4",
    )
    .bind(tenant)
    .bind(limit)
    .bind(like)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(BookDto::from).collect()))
}

async fn create_book(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateBook>,
) -> Result<Json<BookDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(ApiError::Validation("title_required".into()));
    }
    check_len(title, 300, "title_too_long")?;
    check_len(&body.author, 200, "author_too_long")?;
    check_len(&body.category, 100, "category_too_long")?;
    if body.copies_total < 0 {
        return Err(ApiError::Validation("copies_negative".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: BookRow = sqlx::query_as(
        "INSERT INTO library_books \
            (tenant_id, isbn, title, author, category, copies_total, copies_available, shelf) \
         VALUES ($1,$2,$3,$4,$5,$6,$6,$7) \
         RETURNING id, tenant_id, isbn, title, author, category, copies_total, \
                    copies_available, shelf, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.isbn)
    .bind(title)
    .bind(body.author.trim())
    .bind(body.category.trim())
    .bind(body.copies_total)
    .bind(body.shelf.trim())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(BookDto::from(r)))
}

async fn fetch_book(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<BookRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, isbn, title, author, category, copies_total, \
                 copies_available, shelf, active, created_at, updated_at \
           FROM library_books WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

/// `fetch_book` under the same row lock `issue_loan` / `return_loan` take.
/// Any read-modify-write of `copies_available` must go through this, otherwise
/// it clobbers a loan that committed between the SELECT and the UPDATE.
async fn fetch_book_locked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<BookRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, isbn, title, author, category, copies_total, \
                 copies_available, shelf, active, created_at, updated_at \
           FROM library_books WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn get_book(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<BookDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_book(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(BookDto::from(r)))
}

async fn patch_book(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchBook>,
) -> Result<Json<BookDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Locked read: the loaned-out floor check and the absolute
    // `copies_available` write below must both see (and hold) the same row
    // version a concurrent issue/return would take.
    let cur = fetch_book_locked(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if let Some(t) = &body.title {
        if t.trim().is_empty() {
            return Err(ApiError::Validation("title_required".into()));
        }
        check_len(t, 300, "title_too_long")?;
    }
    let copies_total = body.copies_total.unwrap_or(cur.copies_total);
    if copies_total < 0 {
        return Err(ApiError::Validation("copies_negative".into()));
    }
    // Already-loaned copies pin the floor: total can never drop below
    // total - available (the copies currently out on loan).
    let loaned_out = cur.copies_total - cur.copies_available;
    if copies_total < loaned_out {
        return Err(ApiError::Validation("copies_below_loaned_out".into()));
    }
    let copies_available = (cur.copies_available + (copies_total - cur.copies_total)).max(0);
    let title = body.title.as_deref().map(str::trim).unwrap_or(&cur.title);
    let author = body.author.as_deref().unwrap_or(&cur.author);
    let category = body.category.as_deref().unwrap_or(&cur.category);
    let shelf = body.shelf.as_deref().unwrap_or(&cur.shelf);
    let isbn = body.isbn.unwrap_or(cur.isbn);
    let active = body.active.unwrap_or(cur.active);
    let r: BookRow = sqlx::query_as(
        "UPDATE library_books SET title=$2, isbn=$3, author=$4, category=$5, \
                                copies_total=$6, copies_available=$7, shelf=$8, \
                                active=$9, updated_at=now() \
         WHERE id=$1 AND tenant_id=$10 \
         RETURNING id, tenant_id, isbn, title, author, category, copies_total, \
                    copies_available, shelf, active, created_at, updated_at",
    )
    .bind(id)
    .bind(title)
    .bind(isbn)
    .bind(author)
    .bind(category)
    .bind(copies_total)
    .bind(copies_available)
    .bind(shelf)
    .bind(active)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(BookDto::from(r)))
}

async fn delete_book(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Keep loan history honest: a book with live loans cannot be deleted.
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM library_loans WHERE book_id = $1 AND tenant_id = $2 AND status IN ('issued','overdue')",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if live > 0 {
        return Err(ApiError::Conflict("book_has_active_loans".into()));
    }
    let res = sqlx::query("DELETE FROM library_books WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- loans ---

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct LoanRow {
    id: Uuid,
    tenant_id: Uuid,
    book_id: Uuid,
    student_profile_id: Option<Uuid>,
    staff_profile_id: Option<Uuid>,
    issued_on: chrono::NaiveDate,
    due_on: chrono::NaiveDate,
    returned_on: Option<chrono::NaiveDate>,
    fine: BigDecimal,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct LoanDto {
    id: Uuid,
    book_id: Uuid,
    student_profile_id: Option<Uuid>,
    staff_profile_id: Option<Uuid>,
    issued_on: chrono::NaiveDate,
    due_on: chrono::NaiveDate,
    returned_on: Option<chrono::NaiveDate>,
    fine: f64,
    status: String,
}

impl From<LoanRow> for LoanDto {
    fn from(r: LoanRow) -> Self {
        Self {
            id: r.id,
            book_id: r.book_id,
            student_profile_id: r.student_profile_id,
            staff_profile_id: r.staff_profile_id,
            issued_on: r.issued_on,
            due_on: r.due_on,
            returned_on: r.returned_on,
            fine: bd_to_f64(&r.fine),
            status: r.status,
        }
    }
}

#[derive(Deserialize)]
struct IssueLoan {
    book_id: Uuid,
    #[serde(default)]
    student_profile_id: Option<Uuid>,
    #[serde(default)]
    staff_profile_id: Option<Uuid>,
    #[serde(default)]
    issued_on: Option<chrono::NaiveDate>,
    due_on: chrono::NaiveDate,
}

#[derive(Deserialize)]
struct LoanFilter {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    student_profile_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct ReturnLoan {
    #[serde(default)]
    returned_on: Option<chrono::NaiveDate>,
    #[serde(default)]
    fine: f64,
}

async fn list_loans(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<LoanFilter>,
) -> Result<Json<Vec<LoanDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    if let Some(st) = &q.status {
        if !matches!(st.as_str(), "issued" | "returned" | "overdue") {
            return Err(ApiError::Validation("invalid_loan_status".into()));
        }
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // `overdue` is derived, never stored: a live loan past its due date reads
    // as overdue, and `status=overdue` / `status=issued` filter on the same
    // derivation so the two partitions stay disjoint.
    let rows: Vec<LoanRow> = sqlx::query_as(
        "SELECT id, tenant_id, book_id, student_profile_id, staff_profile_id, \
                 issued_on, due_on, returned_on, fine, \
                 CASE WHEN status = 'issued' AND due_on < CURRENT_DATE THEN 'overdue' \
                      ELSE status END AS status, \
                 created_at, updated_at \
           FROM library_loans WHERE tenant_id = $1 \
           AND ($3::text IS NULL \
                OR ($3::text = 'overdue' AND status = 'issued' AND due_on < CURRENT_DATE) \
                OR ($3::text = 'issued' AND status = 'issued' AND due_on >= CURRENT_DATE) \
                OR ($3::text NOT IN ('overdue', 'issued') AND status = $3::text)) \
           AND ($4::uuid IS NULL OR student_profile_id = $4::uuid) \
           ORDER BY issued_on DESC, created_at DESC LIMIT $2 OFFSET $5",
    )
    .bind(tenant)
    .bind(limit)
    .bind(q.status)
    .bind(q.student_profile_id)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(LoanDto::from).collect()))
}

async fn get_loan(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<LoanDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: Option<LoanRow> = sqlx::query_as(
        "SELECT id, tenant_id, book_id, student_profile_id, staff_profile_id, \
                 issued_on, due_on, returned_on, fine, \
                 CASE WHEN status = 'issued' AND due_on < CURRENT_DATE THEN 'overdue' \
                      ELSE status END AS status, \
                 created_at, updated_at \
           FROM library_loans WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(LoanDto::from(r.ok_or(ApiError::NotFound)?)))
}

async fn issue_loan(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<IssueLoan>,
) -> Result<Json<LoanDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if body.student_profile_id.is_none() && body.staff_profile_id.is_none() {
        return Err(ApiError::Validation("borrower_required".into()));
    }
    let today = chrono::Utc::now().date_naive();
    let issued = body.issued_on.unwrap_or(today);
    if body.due_on < issued {
        return Err(ApiError::Validation("due_before_issued".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Lock the book row so two concurrent issues cannot both take the last copy.
    let book: Option<BookRow> = sqlx::query_as(
        "SELECT id, tenant_id, isbn, title, author, category, copies_total, \
                 copies_available, shelf, active, created_at, updated_at \
           FROM library_books WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(body.book_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let book = book.ok_or(ApiError::NotFound)?;
    if !book.active {
        return Err(ApiError::Validation("book_inactive".into()));
    }
    if book.copies_available <= 0 {
        return Err(ApiError::Conflict("no_copies_available".into()));
    }
    if let Some(student_id) = body.student_profile_id {
        require_tenant_student(&mut tx, tenant, student_id).await?;
    }
    if let Some(staff_id) = body.staff_profile_id {
        require_tenant_staff(&mut tx, tenant, staff_id).await?;
    }
    let r: LoanRow = sqlx::query_as(
        "INSERT INTO library_loans \
            (tenant_id, book_id, student_profile_id, staff_profile_id, issued_on, due_on) \
         VALUES ($1,$2,$3,$4,$5,$6) \
         RETURNING id, tenant_id, book_id, student_profile_id, staff_profile_id, \
                    issued_on, due_on, returned_on, fine, \
                    CASE WHEN status = 'issued' AND due_on < CURRENT_DATE THEN 'overdue' \
                         ELSE status END AS status, \
                    created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.book_id)
    .bind(body.student_profile_id)
    .bind(body.staff_profile_id)
    .bind(issued)
    .bind(body.due_on)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    sqlx::query(
        "UPDATE library_books SET copies_available = copies_available - 1, updated_at = now() \
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(body.book_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(LoanDto::from(r)))
}

async fn return_loan(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<ReturnLoan>,
) -> Result<Json<LoanDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if !body.fine.is_finite() || body.fine < 0.0 {
        return Err(ApiError::Validation("fine_invalid".into()));
    }
    let today = chrono::Utc::now().date_naive();
    let returned = body.returned_on.unwrap_or(today);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur: Option<LoanRow> = sqlx::query_as(
        "SELECT id, tenant_id, book_id, student_profile_id, staff_profile_id, \
                 issued_on, due_on, returned_on, fine, status, created_at, updated_at \
           FROM library_loans WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let cur = cur.ok_or(ApiError::NotFound)?;
    if cur.returned_on.is_some() || cur.status == "returned" {
        return Err(ApiError::Conflict("already_returned".into()));
    }
    if returned < cur.issued_on {
        return Err(ApiError::Validation("returned_before_issued".into()));
    }
    // Lock the book row FOR UPDATE (like issue_loan does) before the
    // LEAST(cap+1) increment so concurrent returns for the same book
    // serialize and cannot lost-update copies_available.
    let _book_guard: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM library_books WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(cur.book_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let r: LoanRow = sqlx::query_as(
        "UPDATE library_loans SET returned_on=$2, fine=$3, status='returned', updated_at=now() \
         WHERE id=$1 AND tenant_id=$4 \
         RETURNING id, tenant_id, book_id, student_profile_id, staff_profile_id, \
                    issued_on, due_on, returned_on, fine, status, created_at, updated_at",
    )
    .bind(id)
    .bind(returned)
    .bind(f64_to_bd(body.fine)?)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE library_books SET copies_available = \
            LEAST(copies_total, copies_available + 1), updated_at = now() WHERE id = $1 AND tenant_id = $2",
    )
    .bind(cur.book_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(LoanDto::from(r)))
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct VehicleRow {
    id: Uuid,
    tenant_id: Uuid,
    reg_no: String,
    driver_name: String,
    driver_phone: String,
    capacity: i32,
    route_name: String,
    gps_device_id: Option<String>,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct VehicleDto {
    id: Uuid,
    reg_no: String,
    driver_name: String,
    driver_phone: String,
    capacity: i32,
    route_name: String,
    gps_device_id: Option<String>,
    active: bool,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<VehicleRow> for VehicleDto {
    fn from(r: VehicleRow) -> Self {
        Self {
            id: r.id,
            reg_no: r.reg_no,
            driver_name: r.driver_name,
            driver_phone: r.driver_phone,
            capacity: r.capacity,
            route_name: r.route_name,
            gps_device_id: r.gps_device_id,
            active: r.active,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct CreateVehicle {
    reg_no: String,
    #[serde(default)]
    driver_name: String,
    #[serde(default)]
    driver_phone: String,
    capacity: i32,
    #[serde(default)]
    route_name: String,
    #[serde(default)]
    gps_device_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct PatchVehicle {
    #[serde(default)]
    reg_no: Option<String>,
    #[serde(default)]
    driver_name: Option<String>,
    #[serde(default)]
    driver_phone: Option<String>,
    #[serde(default)]
    capacity: Option<i32>,
    #[serde(default)]
    route_name: Option<String>,
    #[serde(default)]
    gps_device_id: Option<Option<String>>,
    #[serde(default)]
    active: Option<bool>,
}

async fn list_vehicles(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<VehicleDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let like = q.q.as_deref().map(|v| format!("%{v}%"));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<VehicleRow> = sqlx::query_as(
        "SELECT id, tenant_id, reg_no, driver_name, driver_phone, capacity, route_name, \
                 gps_device_id, active, created_at, updated_at \
           FROM vehicles WHERE tenant_id = $1 \
           AND ($3::text IS NULL OR reg_no ILIKE $3::text OR driver_name ILIKE $3::text) \
           ORDER BY reg_no ASC LIMIT $2 OFFSET $4",
    )
    .bind(tenant)
    .bind(limit)
    .bind(like)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(VehicleDto::from).collect()))
}

async fn create_vehicle(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateVehicle>,
) -> Result<Json<VehicleDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let reg = body.reg_no.trim();
    if reg.is_empty() {
        return Err(ApiError::Validation("reg_no_required".into()));
    }
    check_len(reg, 32, "reg_no_too_long")?;
    if body.capacity <= 0 {
        return Err(ApiError::Validation("capacity_invalid".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: VehicleRow = sqlx::query_as(
        "INSERT INTO vehicles (tenant_id, reg_no, driver_name, driver_phone, capacity, route_name, gps_device_id) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, tenant_id, reg_no, driver_name, driver_phone, capacity, route_name, \
                    gps_device_id, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(reg)
    .bind(body.driver_name.trim())
    .bind(body.driver_phone.trim())
    .bind(body.capacity)
    .bind(body.route_name.trim())
    .bind(body.gps_device_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if unique_on(&e, "vehicles_tenant_reg_no_key") || is_unique_violation(&e) {
            ApiError::Conflict("reg_no_taken".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(VehicleDto::from(r)))
}

async fn fetch_vehicle(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<VehicleRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, reg_no, driver_name, driver_phone, capacity, route_name, \
                 gps_device_id, active, created_at, updated_at \
           FROM vehicles WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn get_vehicle(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<VehicleDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_vehicle(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(VehicleDto::from(r)))
}

async fn patch_vehicle(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchVehicle>,
) -> Result<Json<VehicleDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if let Some(c) = body.capacity {
        if c <= 0 {
            return Err(ApiError::Validation("capacity_invalid".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur = fetch_vehicle(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let reg = body.reg_no.as_deref().map(str::trim).unwrap_or(&cur.reg_no);
    if reg.is_empty() {
        return Err(ApiError::Validation("reg_no_required".into()));
    }
    let r: Result<VehicleRow, sqlx::Error> = sqlx::query_as(
        "UPDATE vehicles SET reg_no=$2, driver_name=$3, driver_phone=$4, capacity=$5, \
                            route_name=$6, gps_device_id=$7, active=$8, updated_at=now() \
         WHERE id=$1 AND tenant_id=$9 \
         RETURNING id, tenant_id, reg_no, driver_name, driver_phone, capacity, route_name, \
                    gps_device_id, active, created_at, updated_at",
    )
    .bind(id)
    .bind(reg)
    .bind(body.driver_name.as_deref().unwrap_or(&cur.driver_name))
    .bind(body.driver_phone.as_deref().unwrap_or(&cur.driver_phone))
    .bind(body.capacity.unwrap_or(cur.capacity))
    .bind(body.route_name.as_deref().unwrap_or(&cur.route_name))
    .bind(body.gps_device_id.unwrap_or(cur.gps_device_id))
    .bind(body.active.unwrap_or(cur.active))
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await;
    let r = r.map_err(|e| {
        if unique_on(&e, "vehicles_tenant_reg_no_key") || is_unique_violation(&e) {
            ApiError::Conflict("reg_no_taken".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(VehicleDto::from(r)))
}

async fn delete_vehicle(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Routes keep running with another bus: null the link, keep the route.
    sqlx::query(
        "UPDATE transport_routes SET vehicle_id = NULL WHERE vehicle_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let res = sqlx::query("DELETE FROM vehicles WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- transport routes + assignments ---

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct RouteRow {
    id: Uuid,
    tenant_id: Uuid,
    name: String,
    stops: serde_json::Value,
    vehicle_id: Option<Uuid>,
    fee_monthly: BigDecimal,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct RouteDto {
    id: Uuid,
    name: String,
    stops: serde_json::Value,
    vehicle_id: Option<Uuid>,
    fee_monthly: f64,
    active: bool,
    rider_count: i64,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
struct CreateRoute {
    name: String,
    #[serde(default = "default_stops")]
    stops: serde_json::Value,
    #[serde(default)]
    vehicle_id: Option<Uuid>,
    #[serde(default)]
    fee_monthly: f64,
}

fn default_stops() -> serde_json::Value {
    serde_json::json!([])
}

#[derive(Deserialize, Default)]
struct PatchRoute {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    stops: Option<serde_json::Value>,
    #[serde(default)]
    vehicle_id: Option<Option<Uuid>>,
    #[serde(default)]
    fee_monthly: Option<f64>,
    #[serde(default)]
    active: Option<bool>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct AssignmentRow {
    tenant_id: Uuid,
    student_profile_id: Uuid,
    route_id: Uuid,
    pickup_stop: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct AssignmentDto {
    student_profile_id: Uuid,
    route_id: Uuid,
    pickup_stop: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

async fn route_dto(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    r: RouteRow,
) -> Result<RouteDto, ApiError> {
    let riders: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transport_assignments WHERE route_id = $1 AND tenant_id = $2",
    )
    .bind(r.id)
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(RouteDto {
        id: r.id,
        name: r.name,
        stops: r.stops,
        vehicle_id: r.vehicle_id,
        fee_monthly: bd_to_f64(&r.fee_monthly),
        active: r.active,
        rider_count: riders,
        updated_at: r.updated_at,
    })
}

async fn fetch_route(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<RouteRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, name, stops, vehicle_id, fee_monthly, active, created_at, updated_at \
           FROM transport_routes WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

fn validate_stops(v: &serde_json::Value) -> Result<(), ApiError> {
    match v {
        serde_json::Value::Array(stops) => {
            if stops.len() > 100 {
                return Err(ApiError::Validation("too_many_stops".into()));
            }
            for s in stops {
                match s {
                    serde_json::Value::String(name) if !name.trim().is_empty() => {}
                    _ => return Err(ApiError::Validation("stops_must_be_names".into())),
                }
            }
            Ok(())
        }
        _ => Err(ApiError::Validation("stops_must_be_array".into())),
    }
}

async fn list_routes(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<RouteDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<RouteRow> = sqlx::query_as(
        "SELECT id, tenant_id, name, stops, vehicle_id, fee_monthly, active, created_at, updated_at \
           FROM transport_routes WHERE tenant_id = $1 ORDER BY name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let counts: Vec<(Uuid, i64)> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT route_id, COUNT(*) FROM transport_assignments \
             WHERE route_id = ANY($1) AND tenant_id = $2 GROUP BY route_id",
        )
        .bind(&ids)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    let count_of: HashMap<Uuid, i64> = counts.into_iter().collect();
    let out: Vec<RouteDto> = rows
        .into_iter()
        .map(|r| {
            let riders = count_of.get(&r.id).copied().unwrap_or(0);
            RouteDto {
                id: r.id,
                name: r.name,
                stops: r.stops,
                vehicle_id: r.vehicle_id,
                fee_monthly: bd_to_f64(&r.fee_monthly),
                active: r.active,
                rider_count: riders,
                updated_at: r.updated_at,
            }
        })
        .collect();
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

async fn create_route(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateRoute>,
) -> Result<Json<RouteDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    check_len(name, 200, "name_too_long")?;
    validate_stops(&body.stops)?;
    if !body.fee_monthly.is_finite() || body.fee_monthly < 0.0 {
        return Err(ApiError::Validation("fee_invalid".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if let Some(vid) = body.vehicle_id {
        if fetch_vehicle(&mut tx, tenant, vid).await?.is_none() {
            return Err(ApiError::Validation("vehicle_not_found".into()));
        }
    }
    let r: RouteRow = sqlx::query_as(
        "INSERT INTO transport_routes (tenant_id, name, stops, vehicle_id, fee_monthly) \
         VALUES ($1,$2,$3,$4,$5) \
         RETURNING id, tenant_id, name, stops, vehicle_id, fee_monthly, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(name)
    .bind(body.stops)
    .bind(body.vehicle_id)
    .bind(f64_to_bd(body.fee_monthly)?)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    let dto = route_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn get_route(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<RouteDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_route(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let dto = route_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn patch_route(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchRoute>,
) -> Result<Json<RouteDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur = fetch_route(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if let Some(n) = &body.name {
        if n.trim().is_empty() {
            return Err(ApiError::Validation("name_required".into()));
        }
        check_len(n, 200, "name_too_long")?;
    }
    if let Some(stops) = &body.stops {
        validate_stops(stops)?;
    }
    let fee = body
        .fee_monthly
        .unwrap_or_else(|| bd_to_f64(&cur.fee_monthly));
    if !fee.is_finite() || fee < 0.0 {
        return Err(ApiError::Validation("fee_invalid".into()));
    }
    let vehicle_id = body.vehicle_id.unwrap_or(cur.vehicle_id);
    if let Some(vid) = vehicle_id {
        if fetch_vehicle(&mut tx, tenant, vid).await?.is_none() {
            return Err(ApiError::Validation("vehicle_not_found".into()));
        }
    }
    let r: RouteRow = sqlx::query_as(
        "UPDATE transport_routes SET name=$2, stops=$3, vehicle_id=$4, fee_monthly=$5, \
                                    active=$6, updated_at=now() \
         WHERE id=$1 AND tenant_id=$7 \
         RETURNING id, tenant_id, name, stops, vehicle_id, fee_monthly, active, created_at, updated_at",
    )
    .bind(id)
    .bind(body.name.as_deref().map(str::trim).unwrap_or(&cur.name))
    .bind(body.stops.unwrap_or(cur.stops))
    .bind(vehicle_id)
    .bind(f64_to_bd(fee)?)
    .bind(body.active.unwrap_or(cur.active))
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, "already_exists"))?;
    let dto = route_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn delete_route(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Assignments cascade to this delete; refuse while riders are attached so
    // a route with students is never removed by accident.
    let riders: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transport_assignments WHERE route_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if riders > 0 {
        return Err(ApiError::Conflict("route_has_riders".into()));
    }
    let res = sqlx::query("DELETE FROM transport_routes WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct CreateAssignment {
    student_profile_id: Uuid,
    #[serde(default)]
    pickup_stop: String,
}

async fn list_assignments(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(route_id): Path<Uuid>,
) -> Result<Json<Vec<AssignmentDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_route(&mut tx, tenant, route_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows: Vec<AssignmentRow> = sqlx::query_as(
        "SELECT tenant_id, student_profile_id, route_id, pickup_stop, created_at \
           FROM transport_assignments WHERE route_id = $1 AND tenant_id = $2 \
           ORDER BY created_at ASC",
    )
    .bind(route_id)
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| AssignmentDto {
                student_profile_id: r.student_profile_id,
                route_id: r.route_id,
                pickup_stop: r.pickup_stop,
                created_at: r.created_at,
            })
            .collect(),
    ))
}

async fn create_assignment(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(route_id): Path<Uuid>,
    Json(body): Json<CreateAssignment>,
) -> Result<Json<AssignmentDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    check_len(&body.pickup_stop, 200, "pickup_stop_too_long")?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_route(&mut tx, tenant, route_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    require_tenant_student(&mut tx, tenant, body.student_profile_id).await?;
    let r: Result<AssignmentRow, sqlx::Error> = sqlx::query_as(
        "INSERT INTO transport_assignments (tenant_id, student_profile_id, route_id, pickup_stop) \
         VALUES ($1,$2,$3,$4) \
         RETURNING tenant_id, student_profile_id, route_id, pickup_stop, created_at",
    )
    .bind(tenant)
    .bind(body.student_profile_id)
    .bind(route_id)
    .bind(body.pickup_stop.trim())
    .fetch_one(&mut *tx)
    .await;
    let r = r.map_err(|e| {
        if is_unique_violation(&e) {
            ApiError::Conflict("already_assigned".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(AssignmentDto {
        student_profile_id: r.student_profile_id,
        route_id: r.route_id,
        pickup_stop: r.pickup_stop,
        created_at: r.created_at,
    }))
}

async fn delete_assignment(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((route_id, student_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let res = sqlx::query(
        "DELETE FROM transport_assignments \
         WHERE route_id = $1 AND student_profile_id = $2 AND tenant_id = $3",
    )
    .bind(route_id)
    .bind(student_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Hostel
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct BlockRow {
    id: Uuid,
    tenant_id: Uuid,
    campus_id: Option<Uuid>,
    name: String,
    warden: String,
    capacity: i32,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct BlockDto {
    id: Uuid,
    campus_id: Option<Uuid>,
    name: String,
    warden: String,
    capacity: i32,
    active: bool,
    occupied: i64,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
struct CreateBlock {
    name: String,
    #[serde(default)]
    campus_id: Option<Uuid>,
    #[serde(default)]
    warden: String,
    capacity: i32,
}

#[derive(Deserialize, Default)]
struct PatchBlock {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    campus_id: Option<Option<Uuid>>,
    #[serde(default)]
    warden: Option<String>,
    #[serde(default)]
    capacity: Option<i32>,
    #[serde(default)]
    active: Option<bool>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct AllocationRow {
    id: Uuid,
    tenant_id: Uuid,
    block_id: Uuid,
    room_no: String,
    bed_no: String,
    student_profile_id: Uuid,
    from_date: chrono::NaiveDate,
    to_date: Option<chrono::NaiveDate>,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct AllocationDto {
    id: Uuid,
    block_id: Uuid,
    room_no: String,
    bed_no: String,
    student_profile_id: Uuid,
    from_date: chrono::NaiveDate,
    to_date: Option<chrono::NaiveDate>,
    status: String,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<AllocationRow> for AllocationDto {
    fn from(r: AllocationRow) -> Self {
        Self {
            id: r.id,
            block_id: r.block_id,
            room_no: r.room_no,
            bed_no: r.bed_no,
            student_profile_id: r.student_profile_id,
            from_date: r.from_date,
            to_date: r.to_date,
            status: r.status,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct CreateAllocation {
    block_id: Uuid,
    room_no: String,
    #[serde(default)]
    bed_no: String,
    student_profile_id: Uuid,
    from_date: chrono::NaiveDate,
    #[serde(default)]
    to_date: Option<chrono::NaiveDate>,
}

#[derive(Deserialize, Default)]
struct PatchAllocation {
    #[serde(default)]
    room_no: Option<String>,
    #[serde(default)]
    bed_no: Option<String>,
    #[serde(default)]
    to_date: Option<Option<chrono::NaiveDate>>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize, Default)]
struct AllocationFilter {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    block_id: Option<Uuid>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    student_profile_id: Option<Uuid>,
}

fn validate_allocation_status(s: &str) -> Result<(), ApiError> {
    if matches!(s, "active" | "vacated" | "reserved") {
        Ok(())
    } else {
        Err(ApiError::Validation("invalid_allocation_status".into()))
    }
}

async fn fetch_block(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<BlockRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, campus_id, name, warden, capacity, active, created_at, updated_at \
           FROM hostel_blocks WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn block_dto(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    r: BlockRow,
) -> Result<BlockDto, ApiError> {
    let occupied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hostel_allocations WHERE block_id = $1 AND tenant_id = $2 AND status = 'active'",
    )
    .bind(r.id)
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(BlockDto {
        id: r.id,
        campus_id: r.campus_id,
        name: r.name,
        warden: r.warden,
        capacity: r.capacity,
        active: r.active,
        occupied,
        updated_at: r.updated_at,
    })
}

async fn list_blocks(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<BlockDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<BlockRow> = sqlx::query_as(
        "SELECT id, tenant_id, campus_id, name, warden, capacity, active, created_at, updated_at \
           FROM hostel_blocks WHERE tenant_id = $1 ORDER BY name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let counts: Vec<(Uuid, i64)> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT block_id, COUNT(*) FROM hostel_allocations \
             WHERE block_id = ANY($1) AND tenant_id = $2 AND status = 'active' GROUP BY block_id",
        )
        .bind(&ids)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    let count_of: HashMap<Uuid, i64> = counts.into_iter().collect();
    let out: Vec<BlockDto> = rows
        .into_iter()
        .map(|r| {
            let occupied = count_of.get(&r.id).copied().unwrap_or(0);
            BlockDto {
                id: r.id,
                campus_id: r.campus_id,
                name: r.name,
                warden: r.warden,
                capacity: r.capacity,
                active: r.active,
                occupied,
                updated_at: r.updated_at,
            }
        })
        .collect();
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

async fn create_block(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateBlock>,
) -> Result<Json<BlockDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    check_len(name, 200, "name_too_long")?;
    if body.capacity < 0 {
        return Err(ApiError::Validation("capacity_negative".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: BlockRow = sqlx::query_as(
        "INSERT INTO hostel_blocks (tenant_id, campus_id, name, warden, capacity) \
         VALUES ($1,$2,$3,$4,$5) \
         RETURNING id, tenant_id, campus_id, name, warden, capacity, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.campus_id)
    .bind(name)
    .bind(body.warden.trim())
    .bind(body.capacity)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if unique_on(&e, "hostel_blocks_tenant_name_key") || is_unique_violation(&e) {
            ApiError::Conflict("block_name_taken".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    let dto = block_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn get_block(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<BlockDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_block(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let dto = block_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn patch_block(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchBlock>,
) -> Result<Json<BlockDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur = fetch_block(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if let Some(n) = &body.name {
        if n.trim().is_empty() {
            return Err(ApiError::Validation("name_required".into()));
        }
        check_len(n, 200, "name_too_long")?;
    }
    let capacity = body.capacity.unwrap_or(cur.capacity);
    if capacity < 0 {
        return Err(ApiError::Validation("capacity_negative".into()));
    }
    let occupied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hostel_allocations WHERE block_id = $1 AND tenant_id = $2 AND status = 'active'",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if capacity < occupied as i32 {
        return Err(ApiError::Validation("capacity_below_occupancy".into()));
    }
    let r: Result<BlockRow, sqlx::Error> = sqlx::query_as(
        "UPDATE hostel_blocks SET name=$2, campus_id=$3, warden=$4, capacity=$5, active=$6, \
                                 updated_at=now() \
         WHERE id=$1 AND tenant_id=$7 \
         RETURNING id, tenant_id, campus_id, name, warden, capacity, active, created_at, updated_at",
    )
    .bind(id)
    .bind(body.name.as_deref().map(str::trim).unwrap_or(&cur.name))
    .bind(body.campus_id.unwrap_or(cur.campus_id))
    .bind(body.warden.as_deref().unwrap_or(&cur.warden))
    .bind(capacity)
    .bind(body.active.unwrap_or(cur.active))
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await;
    let r = r.map_err(|e| {
        if unique_on(&e, "hostel_blocks_tenant_name_key") || is_unique_violation(&e) {
            ApiError::Conflict("block_name_taken".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    let dto = block_dto(&mut tx, tenant, r).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(dto))
}

async fn delete_block(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_teacher(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hostel_allocations WHERE block_id = $1 AND tenant_id = $2 AND status = 'active'",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if live > 0 {
        return Err(ApiError::Conflict("block_has_occupants".into()));
    }
    let res = sqlx::query("DELETE FROM hostel_blocks WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_allocations(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<AllocationFilter>,
) -> Result<Json<Vec<AllocationDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    if let Some(st) = &q.status {
        validate_allocation_status(st)?;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<AllocationRow> = sqlx::query_as(
        "SELECT id, tenant_id, block_id, room_no, bed_no, student_profile_id, from_date, \
                 to_date, status, created_at, updated_at \
           FROM hostel_allocations WHERE tenant_id = $1 \
           AND ($3::uuid IS NULL OR block_id = $3::uuid) \
           AND ($4::text IS NULL OR status = $4::text) \
           AND ($5::uuid IS NULL OR student_profile_id = $5::uuid) \
           ORDER BY from_date DESC LIMIT $2 OFFSET $6",
    )
    .bind(tenant)
    .bind(limit)
    .bind(q.block_id)
    .bind(q.status)
    .bind(q.student_profile_id)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(AllocationDto::from).collect()))
}

async fn fetch_allocation(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<AllocationRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, block_id, room_no, bed_no, student_profile_id, from_date, \
                 to_date, status, created_at, updated_at \
           FROM hostel_allocations WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn create_allocation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateAllocation>,
) -> Result<Json<AllocationDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let room = body.room_no.trim();
    if room.is_empty() {
        return Err(ApiError::Validation("room_no_required".into()));
    }
    check_len(room, 32, "room_no_too_long")?;
    check_len(&body.bed_no, 32, "bed_no_too_long")?;
    if let Some(to) = body.to_date {
        if to < body.from_date {
            return Err(ApiError::Validation("to_before_from".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let block = fetch_block(&mut tx, tenant, body.block_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !block.active {
        return Err(ApiError::Validation("block_inactive".into()));
    }
    // Lock the hostel block row FOR UPDATE before the occupancy COUNT so
    // concurrent allocations serialize on the block and cannot jointly
    // overshoot capacity (block_full check-then-insert race).
    sqlx::query("SELECT id FROM hostel_blocks WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(body.block_id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let occupied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hostel_allocations WHERE block_id = $1 AND tenant_id = $2 AND status = 'active'",
    )
    .bind(body.block_id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if occupied >= block.capacity as i64 {
        return Err(ApiError::Conflict("block_full".into()));
    }
    require_tenant_student(&mut tx, tenant, body.student_profile_id).await?;
    let r: Result<AllocationRow, sqlx::Error> = sqlx::query_as(
        "INSERT INTO hostel_allocations \
            (tenant_id, block_id, room_no, bed_no, student_profile_id, from_date, to_date) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, tenant_id, block_id, room_no, bed_no, student_profile_id, from_date, \
                    to_date, status, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.block_id)
    .bind(room)
    .bind(body.bed_no.trim())
    .bind(body.student_profile_id)
    .bind(body.from_date)
    .bind(body.to_date)
    .fetch_one(&mut *tx)
    .await;
    let r = r.map_err(|e| {
        if unique_on(&e, "hostel_allocations_active_bed_uidx") {
            ApiError::Conflict("bed_occupied".into())
        } else if unique_on(&e, "hostel_allocations_active_student_uidx") {
            ApiError::Conflict("student_already_allocated".into())
        } else if is_unique_violation(&e) {
            ApiError::Conflict("already_exists".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(AllocationDto::from(r)))
}

async fn get_allocation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AllocationDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_allocation(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(AllocationDto::from(r)))
}

async fn patch_allocation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchAllocation>,
) -> Result<Json<AllocationDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if let Some(st) = &body.status {
        validate_allocation_status(st)?;
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur = fetch_allocation(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let room = body
        .room_no
        .as_deref()
        .map(str::trim)
        .unwrap_or(&cur.room_no);
    if room.is_empty() {
        return Err(ApiError::Validation("room_no_required".into()));
    }
    let bed = body.bed_no.as_deref().unwrap_or(&cur.bed_no);
    let to_date = body.to_date.unwrap_or(cur.to_date);
    if let Some(to) = to_date {
        if to < cur.from_date {
            return Err(ApiError::Validation("to_before_from".into()));
        }
    }
    let status = body.status.as_deref().unwrap_or(&cur.status);
    // Re-entering `active` has to clear the same capacity gate create_allocation
    // enforces; without it, vacate → allocate a replacement → PATCH the vacated
    // row back to `active` overshoots the block (the bed/student partial unique
    // indexes are per-bed and per-student, not per-block).
    if status == "active" && cur.status != "active" {
        // Lock the block first (as create_allocation does) so capacity and
        // occupancy are both read from the same serialized snapshot.
        sqlx::query("SELECT id FROM hostel_blocks WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
            .bind(cur.block_id)
            .bind(tenant)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        let block = fetch_block(&mut tx, tenant, cur.block_id)
            .await?
            .ok_or(ApiError::NotFound)?;
        let occupied: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM hostel_allocations WHERE block_id = $1 AND tenant_id = $2 AND status = 'active'",
        )
        .bind(cur.block_id)
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if occupied >= block.capacity as i64 {
            return Err(ApiError::Conflict("block_full".into()));
        }
    }
    // Vacating frees the bed/student guards; (re)activating re-checks them.
    let r: Result<AllocationRow, sqlx::Error> = sqlx::query_as(
        "UPDATE hostel_allocations SET room_no=$2, bed_no=$3, to_date=$4, status=$5, \
                                      updated_at=now() \
         WHERE id=$1 AND tenant_id=$6 \
         RETURNING id, tenant_id, block_id, room_no, bed_no, student_profile_id, from_date, \
                    to_date, status, created_at, updated_at",
    )
    .bind(id)
    .bind(room)
    .bind(bed)
    .bind(to_date)
    .bind(status)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await;
    let r = r.map_err(|e| {
        if unique_on(&e, "hostel_allocations_active_bed_uidx") {
            ApiError::Conflict("bed_occupied".into())
        } else if unique_on(&e, "hostel_allocations_active_student_uidx") {
            ApiError::Conflict("student_already_allocated".into())
        } else if is_unique_violation(&e) {
            ApiError::Conflict("already_exists".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(AllocationDto::from(r)))
}

async fn delete_allocation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM hostel_allocations WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct ItemRow {
    id: Uuid,
    tenant_id: Uuid,
    campus_id: Option<Uuid>,
    name: String,
    sku: String,
    category: String,
    qty_on_hand: i32,
    reorder_level: i32,
    unit_price: BigDecimal,
    active: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct ItemDto {
    id: Uuid,
    campus_id: Option<Uuid>,
    name: String,
    sku: String,
    category: String,
    qty_on_hand: i32,
    reorder_level: i32,
    unit_price: f64,
    active: bool,
    low_stock: bool,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<ItemRow> for ItemDto {
    fn from(r: ItemRow) -> Self {
        let low = r.active && r.qty_on_hand <= r.reorder_level;
        Self {
            id: r.id,
            campus_id: r.campus_id,
            name: r.name,
            sku: r.sku,
            category: r.category,
            qty_on_hand: r.qty_on_hand,
            reorder_level: r.reorder_level,
            unit_price: bd_to_f64(&r.unit_price),
            active: r.active,
            low_stock: low,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct CreateItem {
    name: String,
    sku: String,
    #[serde(default = "default_category")]
    category: String,
    #[serde(default)]
    campus_id: Option<Uuid>,
    #[serde(default)]
    qty_on_hand: i32,
    #[serde(default)]
    reorder_level: i32,
    #[serde(default)]
    unit_price: f64,
}

#[derive(Deserialize, Default)]
struct PatchItem {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    campus_id: Option<Option<Uuid>>,
    #[serde(default)]
    reorder_level: Option<i32>,
    #[serde(default)]
    unit_price: Option<f64>,
    #[serde(default)]
    active: Option<bool>,
}

#[allow(dead_code)]
#[derive(sqlx::FromRow)]
struct TxnRow {
    id: Uuid,
    tenant_id: Uuid,
    item_id: Uuid,
    kind: String,
    qty: i32,
    ref_no: Option<String>,
    done_by: Option<Uuid>,
    notes: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct TxnDto {
    id: Uuid,
    item_id: Uuid,
    kind: String,
    qty: i32,
    ref_no: Option<String>,
    done_by: Option<Uuid>,
    notes: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}

impl From<TxnRow> for TxnDto {
    fn from(r: TxnRow) -> Self {
        Self {
            id: r.id,
            item_id: r.item_id,
            kind: r.kind,
            qty: r.qty,
            ref_no: r.ref_no,
            done_by: r.done_by,
            notes: r.notes,
            created_at: r.created_at,
        }
    }
}

#[derive(Deserialize)]
struct CreateTxn {
    /// `in` (restock), `out` (consume/issue), `adjust` (signed correction).
    kind: String,
    /// `in`/`out`: must be > 0. `adjust`: any non-zero (negative removes).
    qty: i32,
    #[serde(default)]
    ref_no: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Deserialize, Default)]
struct ItemFilter {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    low_stock: Option<bool>,
}

async fn fetch_item(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<ItemRow>, ApiError> {
    sqlx::query_as(
        "SELECT id, tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, \
                 unit_price, active, created_at, updated_at \
           FROM inventory_items WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn list_items(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ItemFilter>,
) -> Result<Json<Vec<ItemDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.offset.unwrap_or(0).max(0);
    let like = q.q.as_deref().map(|v| format!("%{v}%"));
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let rows: Vec<ItemRow> = sqlx::query_as(
        "SELECT id, tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, \
                 unit_price, active, created_at, updated_at \
           FROM inventory_items WHERE tenant_id = $1 \
           AND ($3::text IS NULL OR name ILIKE $3::text OR sku ILIKE $3::text) \
           AND ($4::text IS NULL OR category = $4::text) \
           AND ($5::bool IS NULL OR ($5::bool = true AND qty_on_hand <= reorder_level)) \
           ORDER BY name ASC LIMIT $2 OFFSET $6",
    )
    .bind(tenant)
    .bind(limit)
    .bind(like)
    .bind(q.category)
    .bind(q.low_stock)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(ItemDto::from).collect()))
}

async fn create_item(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateItem>,
) -> Result<Json<ItemDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    let name = body.name.trim();
    let sku = body.sku.trim();
    if name.is_empty() {
        return Err(ApiError::Validation("name_required".into()));
    }
    if sku.is_empty() {
        return Err(ApiError::Validation("sku_required".into()));
    }
    check_len(name, 300, "name_too_long")?;
    check_len(sku, 64, "sku_too_long")?;
    if body.qty_on_hand < 0 || body.reorder_level < 0 {
        return Err(ApiError::Validation("qty_negative".into()));
    }
    if !body.unit_price.is_finite() || body.unit_price < 0.0 {
        return Err(ApiError::Validation("unit_price_invalid".into()));
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r: ItemRow = sqlx::query_as(
        "INSERT INTO inventory_items \
            (tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, unit_price) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
         RETURNING id, tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, \
                    unit_price, active, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.campus_id)
    .bind(name)
    .bind(sku)
    .bind(body.category.trim())
    .bind(body.qty_on_hand)
    .bind(body.reorder_level)
    .bind(f64_to_bd(body.unit_price)?)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if unique_on(&e, "inventory_items_tenant_sku_key") || is_unique_violation(&e) {
            ApiError::Conflict("sku_taken".into())
        } else if is_fk_violation(&e) {
            ApiError::Validation("reference_not_found".into())
        } else {
            internal(e)
        }
    })?;
    // Seed the ledger so opening stock is auditable, not a magic number.
    if body.qty_on_hand > 0 {
        sqlx::query(
            "INSERT INTO inventory_txns (tenant_id, item_id, kind, qty, done_by, notes) \
             VALUES ($1,$2,'in',$3,$4,'opening stock')",
        )
        .bind(tenant)
        .bind(r.id)
        .bind(body.qty_on_hand)
        .bind(ctx.user_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(ItemDto::from(r)))
}

async fn get_item(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ItemDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let r = fetch_item(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ItemDto::from(r)))
}

async fn patch_item(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchItem>,
) -> Result<Json<ItemDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if let Some(n) = &body.name {
        if n.trim().is_empty() {
            return Err(ApiError::Validation("name_required".into()));
        }
        check_len(n, 300, "name_too_long")?;
    }
    if let Some(rl) = body.reorder_level {
        if rl < 0 {
            return Err(ApiError::Validation("qty_negative".into()));
        }
    }
    if let Some(p) = body.unit_price {
        if !p.is_finite() || p < 0.0 {
            return Err(ApiError::Validation("unit_price_invalid".into()));
        }
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    let cur = fetch_item(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Stock itself moves ONLY through the txn ledger below — never via PATCH.
    let price = body
        .unit_price
        .unwrap_or_else(|| bd_to_f64(&cur.unit_price));
    let r: ItemRow = sqlx::query_as(
        "UPDATE inventory_items SET name=$2, category=$3, campus_id=$4, reorder_level=$5, \
                                    unit_price=$6, active=$7, updated_at=now() \
         WHERE id=$1 AND tenant_id=$8 \
         RETURNING id, tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, \
                    unit_price, active, created_at, updated_at",
    )
    .bind(id)
    .bind(body.name.as_deref().map(str::trim).unwrap_or(&cur.name))
    .bind(body.category.as_deref().unwrap_or(&cur.category))
    .bind(body.campus_id.unwrap_or(cur.campus_id))
    .bind(body.reorder_level.unwrap_or(cur.reorder_level))
    .bind(f64_to_bd(price)?)
    .bind(body.active.unwrap_or(cur.active))
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(ItemDto::from(r)))
}

async fn list_txns(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(item_id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<TxnDto>>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    if fetch_item(&mut tx, tenant, item_id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let rows: Vec<TxnRow> = sqlx::query_as(
        "SELECT id, tenant_id, item_id, kind, qty, ref_no, done_by, notes, created_at \
           FROM inventory_txns WHERE item_id = $1 AND tenant_id = $2 \
           ORDER BY created_at DESC LIMIT $3 OFFSET $4",
    )
    .bind(item_id)
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(TxnDto::from).collect()))
}

async fn create_txn(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(item_id): Path<Uuid>,
    Json(body): Json<CreateTxn>,
) -> Result<Json<TxnDto>, ApiError> {
    let tenant = require_tenant(&ctx)?;
    require_staff_write(&ctx)?;
    if !matches!(body.kind.as_str(), "in" | "out" | "adjust") {
        return Err(ApiError::Validation("invalid_txn_kind".into()));
    }
    match body.kind.as_str() {
        "in" | "out" if body.qty <= 0 => {
            return Err(ApiError::Validation("txn_qty_must_be_positive".into()));
        }
        "adjust" if body.qty == 0 => {
            return Err(ApiError::Validation("txn_qty_zero".into()));
        }
        _ => {}
    }
    if let Some(n) = &body.notes {
        check_len(n, 1000, "notes_too_long")?;
    }
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(internal)?;
    // Lock the item so concurrent `out` txns cannot both pass the guard.
    let cur: Option<ItemRow> = sqlx::query_as(
        "SELECT id, tenant_id, campus_id, name, sku, category, qty_on_hand, reorder_level, \
                 unit_price, active, created_at, updated_at \
           FROM inventory_items WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(item_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let cur = cur.ok_or(ApiError::NotFound)?;
    if !cur.active {
        return Err(ApiError::Validation("item_inactive".into()));
    }
    let delta = match body.kind.as_str() {
        "in" => body.qty,
        "out" => -body.qty,
        _ => body.qty,
    };
    // Checked: a caller-supplied qty near i32::MAX would otherwise overflow the
    // guard (panicking in debug, wrapping to a misleading `insufficient_stock`
    // in release) instead of being rejected on its own terms.
    let Some(next) = cur.qty_on_hand.checked_add(delta) else {
        return Err(ApiError::Validation("txn_qty_out_of_range".into()));
    };
    if next < 0 {
        return Err(ApiError::Validation("insufficient_stock".into()));
    }
    sqlx::query(
        "UPDATE inventory_items SET qty_on_hand = $2, updated_at = now() WHERE id = $1 AND tenant_id = $3",
    )
    .bind(item_id)
    .bind(next)
    .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let r: TxnRow = sqlx::query_as(
        "INSERT INTO inventory_txns (tenant_id, item_id, kind, qty, ref_no, done_by, notes) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) \
         RETURNING id, tenant_id, item_id, kind, qty, ref_no, done_by, notes, created_at",
    )
    .bind(tenant)
    .bind(item_id)
    .bind(body.kind)
    .bind(body.qty)
    .bind(body.ref_no)
    .bind(ctx.user_id)
    .bind(body.notes)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(TxnDto::from(r)))
}
