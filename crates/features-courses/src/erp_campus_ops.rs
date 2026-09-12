// crates/features-courses/src/erp_campus_ops.rs
//! AulaLite ERP — campus operations (library, transport, hostel, inventory).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_campus.rs`. Numeric
//! counters stay `i32`/`i64`; money-ish doubles (`fine`, `fee_monthly`,
//! `unit_price`) are `f64` on the wire with `#[serde(default)]`.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// Shared tiny helpers (no new deps)
// ---------------------------------------------------------------------------

/// Percent-encode a query value.
pub fn q(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Client-side YYYY-MM-DD check for inline validation.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

/// Lenient f64: accepts `"12.5"`, `12.5`, or `12` (NUMERIC string-or-number).
fn de_money_f64<'de, D>(d: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl Visitor<'_> for V {
        type Value = f64;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a decimal amount as string or number")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<f64, E> {
            v.trim().parse::<f64>().map_err(E::custom)
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<f64, E> {
            v.trim().parse::<f64>().map_err(E::custom)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<f64, E> {
            Ok(v as f64)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<f64, E> {
            Ok(v as f64)
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<f64, E> {
            Ok(v)
        }
    }
    d.deserialize_any(V)
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LibraryBookDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub isbn: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub copies_total: i32,
    #[serde(default)]
    pub copies_available: i32,
    #[serde(default)]
    pub shelf: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LibraryLoanDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub student_profile_id: Option<String>,
    #[serde(default)]
    pub staff_profile_id: Option<String>,
    #[serde(default)]
    pub issued_on: String,
    #[serde(default)]
    pub due_on: String,
    #[serde(default)]
    pub returned_on: Option<String>,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub fine: f64,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct VehicleDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub reg_no: String,
    #[serde(default)]
    pub driver_name: String,
    #[serde(default)]
    pub driver_phone: String,
    #[serde(default)]
    pub capacity: i32,
    #[serde(default)]
    pub route_name: String,
    #[serde(default)]
    pub gps_device_id: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TransportRouteDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub stops: serde_json::Value,
    #[serde(default)]
    pub vehicle_id: Option<String>,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub fee_monthly: f64,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub rider_count: i64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TransportAssignmentDto {
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub route_id: String,
    #[serde(default)]
    pub pickup_stop: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct HostelBlockDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub warden: String,
    #[serde(default)]
    pub capacity: i32,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub occupied: i64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct HostelAllocationDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub block_id: String,
    #[serde(default)]
    pub room_no: String,
    #[serde(default)]
    pub bed_no: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub from_date: String,
    #[serde(default)]
    pub to_date: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct InventoryItemDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sku: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub qty_on_hand: i32,
    #[serde(default)]
    pub reorder_level: i32,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub unit_price: f64,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub low_stock: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct InventoryTxnDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub qty: i32,
    #[serde(default)]
    pub ref_no: Option<String>,
    #[serde(default)]
    pub done_by: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_books(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<LibraryBookDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/library-books?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateBookBody<'a> {
    pub title: &'a str,
    pub copies_total: i32,
}

pub async fn create_book(
    cx: &ApiContext,
    title: &str,
    copies: i32,
) -> Result<LibraryBookDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/library-books",
        Some(&CreateBookBody {
            title,
            copies_total: copies,
        }),
    )
    .await
}

pub async fn delete_book(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/library-books/{id}"),
        None::<&()>,
    )
    .await
}

pub async fn list_loans(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<LibraryLoanDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/library-loans?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct IssueLoanBody<'a> {
    pub book_id: &'a str,
    pub student_profile_id: Option<&'a str>,
    pub due_on: &'a str,
}

pub async fn issue_loan(
    cx: &ApiContext,
    body: &IssueLoanBody<'_>,
) -> Result<LibraryLoanDto, ApiError> {
    fetch_json(cx, "POST", "/v1/library-loans", Some(body)).await
}

pub async fn return_loan(cx: &ApiContext, id: &str) -> Result<LibraryLoanDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/library-loans/{id}/return"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn list_vehicles(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<VehicleDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/vehicles?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateVehicleBody<'a> {
    pub reg_no: &'a str,
    pub capacity: i32,
}

pub async fn create_vehicle(
    cx: &ApiContext,
    reg_no: &str,
    capacity: i32,
) -> Result<VehicleDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/vehicles",
        Some(&CreateVehicleBody { reg_no, capacity }),
    )
    .await
}

pub async fn delete_vehicle(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/vehicles/{id}"), None::<&()>).await
}

pub async fn list_transport_routes(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<TransportRouteDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/transport-routes?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateTransportRouteBody<'a> {
    pub name: &'a str,
}

pub async fn create_transport_route(
    cx: &ApiContext,
    name: &str,
) -> Result<TransportRouteDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/transport-routes",
        Some(&CreateTransportRouteBody { name }),
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateAssignmentBody<'a> {
    pub student_profile_id: &'a str,
    pub pickup_stop: &'a str,
}

pub async fn create_assignment(
    cx: &ApiContext,
    route_id: &str,
    body: &CreateAssignmentBody<'_>,
) -> Result<TransportAssignmentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/transport-routes/{route_id}/assignments"),
        Some(body),
    )
    .await
}

pub async fn delete_transport_route(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/transport-routes/{id}"),
        None::<&()>,
    )
    .await
}

pub async fn list_hostel_blocks(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<HostelBlockDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/hostel-blocks?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateBlockBody<'a> {
    pub name: &'a str,
    pub capacity: i32,
}

pub async fn create_hostel_block(
    cx: &ApiContext,
    name: &str,
    capacity: i32,
) -> Result<HostelBlockDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/hostel-blocks",
        Some(&CreateBlockBody { name, capacity }),
    )
    .await
}

pub async fn delete_hostel_block(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/hostel-blocks/{id}"),
        None::<&()>,
    )
    .await
}

pub async fn list_allocations(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<HostelAllocationDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/hostel-allocations?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateAllocationBody<'a> {
    pub block_id: &'a str,
    pub room_no: &'a str,
    pub bed_no: &'a str,
    pub student_profile_id: &'a str,
    pub from_date: &'a str,
}

pub async fn create_allocation(
    cx: &ApiContext,
    body: &CreateAllocationBody<'_>,
) -> Result<HostelAllocationDto, ApiError> {
    fetch_json(cx, "POST", "/v1/hostel-allocations", Some(body)).await
}

pub async fn list_inventory_items(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<InventoryItemDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/inventory-items?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateItemBody<'a> {
    pub name: &'a str,
    pub sku: &'a str,
}

pub async fn create_inventory_item(
    cx: &ApiContext,
    name: &str,
    sku: &str,
) -> Result<InventoryItemDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/inventory-items",
        Some(&CreateItemBody { name, sku }),
    )
    .await
}

pub async fn list_item_txns(
    cx: &ApiContext,
    item_id: &str,
) -> Result<Vec<InventoryTxnDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/inventory-items/{item_id}/transactions"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateTxnBody<'a> {
    pub kind: &'a str,
    pub qty: i32,
}

pub async fn create_item_txn(
    cx: &ApiContext,
    item_id: &str,
    kind: &str,
    qty: i32,
) -> Result<InventoryTxnDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/inventory-items/{item_id}/transactions"),
        Some(&CreateTxnBody { kind, qty }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// "3/10" availability cell for a book.
pub fn availability_label(b: &LibraryBookDto) -> String {
    format!("{}/{}", b.copies_available, b.copies_total)
}

/// Occupancy "12/50" cell for a hostel block.
pub fn occupancy_label(b: &HostelBlockDto) -> String {
    format!("{}/{}", b.occupied, b.capacity)
}

pub fn book_table_rows(items: &[LibraryBookDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|b| {
            DataTableRow::new(
                b.id.clone(),
                vec![
                    b.title.clone(),
                    b.author.clone(),
                    availability_label(b),
                    b.shelf.clone(),
                ],
            )
        })
        .collect()
}

pub fn inventory_table_rows(items: &[InventoryItemDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|it| {
            DataTableRow::new(
                it.id.clone(),
                vec![
                    it.name.clone(),
                    it.sku.clone(),
                    it.qty_on_hand.to_string(),
                    if it.low_stock {
                        "Low stock".to_string()
                    } else {
                        "OK".to_string()
                    },
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panels
// ---------------------------------------------------------------------------

/// Library: catalog + loans (issue/return) with status filter + pager.
#[component]
pub fn LibraryPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut loan_status = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut title = use_signal(String::new);
    let mut book_copies = use_signal(|| "1".to_string());
    let mut issue_book = use_signal(String::new);
    let mut issue_student = use_signal(String::new);
    let mut issue_due = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let books = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_books(&cx, limit + 1, o).await }
        }
    });
    let books_handle = books;
    let loans = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let st = loan_status();
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                list_loans(&cx, filter, 50, 0).await
            }
        }
    });
    let loans_handle = loans;
    // Perf: memoize the biggest row build (library books).
    let book_rows_memo = use_memo({
        let books = books;
        move || match &*books.read() {
            Some(Ok(items)) => {
                let page: Vec<LibraryBookDto> =
                    items.iter().take(limit as usize).cloned().collect();
                book_table_rows(&page)
            }
            _ => vec![],
        }
    });

    let loan_status_filter = loan_status();
    let books_body: Element = match &*books.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load books: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No books yet".to_string(),
                description: "Catalog the library collection to start issuing loans.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<LibraryBookDto> =
                items.iter().take(limit as usize).cloned().collect();
            let rows = book_rows_memo();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("title", "Title"),
                        DataTableColumn::new("author", "Author"),
                        DataTableColumn::new("avail", "Available"),
                        DataTableColumn::new("shelf", "Shelf"),
                    ],
                    rows,
                    caption: "Library books".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: offset() == 0,
                        on_click: move |_| offset.set((offset() - limit).max(0)),
                    }
                    span { class: "muted", "Offset {offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| offset.set(offset() + limit),
                    }
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for b in &page_items {
                            span { key: "{b.id}",
                                Button {
                                    label: if confirm_armed() == Some(b.id.clone()) { "Click again to confirm".to_string() } else { format!("Delete {}", b.title) },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = b.id.clone();
                                        let books_handle = books_handle;
                                        let mut confirm_armed = confirm_armed;
                                        move |_| {
                                            if confirm_armed() != Some(id.clone()) {
                                                confirm_armed.set(Some(id.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut books_handle = books_handle;
                                            spawn(async move {
                                                match delete_book(&cx, &id).await {
                                                    Ok(_) => books_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let loans_body: Element = match &*loans.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load loans: {e}" } },
        Some(Ok(items)) if items.is_empty() => {
            rsx! { p { class: "muted", "No loans in this view." } }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("due", "Due on"),
                    DataTableColumn::new("status", "Status"),
                    DataTableColumn::new("fine", "Fine"),
                ],
                rows: items
                    .iter()
                    .map(|l| DataTableRow::new(l.id.clone(), vec![l.due_on.clone(), l.status.clone(), l.fine.to_string()]))
                    .collect(),
                caption: "Library loans".to_string(),
            }
            p { class: "muted", "Showing first 50 loans in this view." }
            if can_write {
                div { class: "erp-inline-actions",
                    for l in items {
                        if l.status == "issued" {
                            span { key: "{l.id}",
                                Button {
                                    label: "Mark returned".to_string(),
                                    variant: ButtonVariant::Secondary,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = l.id.clone();
                                        let loans_handle = loans_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut loans_handle = loans_handle;
                                            spawn(async move {
                                                match return_loan(&cx, &id).await {
                                                    Ok(_) => loans_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Return failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
            }
        },
    };

    rsx! {
        section { class: "erp-panel erp-library",
            h2 { class: "erp-panel-title", "Library" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if can_write {
                Card {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: title(),
                            placeholder: "New book title".to_string(),
                            on_input: move |v| title.set(v),
                        }
                        Input {
                            value: book_copies(),
                            placeholder: "Copies (default 1)".to_string(),
                            on_input: move |v| book_copies.set(v),
                        }
                        if !book_copies().trim().is_empty() && book_copies().trim().parse::<i32>().is_err() {
                            p { class: "error", "Copies must be a whole number." }
                        }
                        Button {
                            label: "Add book".to_string(),
                            disabled: title().trim().is_empty() || (!book_copies().trim().is_empty() && book_copies().trim().parse::<i32>().is_err()),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut books_handle = books_handle;
                                    let (t, c_raw) = (title().trim().to_string(), book_copies().trim().to_string());
                                    if !c_raw.is_empty() && c_raw.parse::<i32>().is_err() {
                                        msg.set(Some("Copies must be a whole number.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let copies: i32 = if c_raw.is_empty() { 1 } else { c_raw.parse::<i32>().unwrap_or(1) }.max(1);
                                        match create_book(&cx, &t, copies).await {
                                            Ok(_) => {
                                                title.set(String::new());
                                                books_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {books_body}
            h3 { class: "erp-subhead", "Loans" }
            div { class: "erp-filters",
                label { r#for: "loan-status", "Status" }
                select {
                    id: "loan-status",
                    value: "{loan_status_filter}",
                    onchange: move |evt| loan_status.set(evt.value()),
                    option { value: "", "All" }
                    option { value: "issued", "Issued" }
                    option { value: "returned", "Returned" }
                    option { value: "overdue", "Overdue" }
                }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: issue_book(),
                        placeholder: "Book id".to_string(),
                        on_input: move |v| issue_book.set(v),
                    }
                    Input {
                        value: issue_student(),
                        placeholder: "Student profile id (optional)".to_string(),
                        on_input: move |v| issue_student.set(v),
                    }
                    Input {
                        value: issue_due(),
                        placeholder: "Due (YYYY-MM-DD)".to_string(),
                        on_input: move |v| issue_due.set(v),
                    }
                    if !issue_due().trim().is_empty() && !is_valid_ymd(&issue_due()) {
                        p { class: "error", "Due date must be YYYY-MM-DD." }
                    }
                    Button {
                        label: "Issue loan".to_string(),
                        disabled: issue_book().trim().is_empty() || issue_due().trim().is_empty() || !is_valid_ymd(&issue_due()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut loans_handle = loans_handle;
                                let mut books_handle = books_handle;
                                let (book, student, due) = (issue_book().trim().to_string(), issue_student().trim().to_string(), issue_due().trim().to_string());
                                if !is_valid_ymd(&due) {
                                    msg.set(Some("Due date must be YYYY-MM-DD.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let body = IssueLoanBody {
                                        book_id: &book,
                                        student_profile_id: if student.is_empty() { None } else { Some(student.as_str()) },
                                        due_on: &due,
                                    };
                                    match issue_loan(&cx, &body).await {
                                        Ok(_) => {
                                            issue_book.set(String::new());
                                            issue_student.set(String::new());
                                            loans_handle.restart();
                                            books_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Issue failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {loans_body}
        }
    }
}

/// Transport: vehicles + routes with gated CRUD.
#[component]
pub fn TransportPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut reg_no = use_signal(String::new);
    let mut vehicle_cap = use_signal(|| "40".to_string());
    let mut route_name = use_signal(String::new);
    let mut rider_route = use_signal(String::new);
    let mut rider_student = use_signal(String::new);
    let mut rider_stop = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let vehicles = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_vehicles(&cx, 50, 0).await }
        }
    });
    let vehicles_handle = vehicles;
    let routes = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_transport_routes(&cx, 50, 0).await }
        }
    });
    let routes_handle = routes;

    let vehicles_body: Element = match &*vehicles.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load vehicles: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No vehicles".to_string(),
                description: "Register buses and vans to run transport routes.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("reg", "Reg no."),
                    DataTableColumn::new("driver", "Driver"),
                    DataTableColumn::new("cap", "Capacity"),
                    DataTableColumn::new("route", "Route"),
                ],
                rows: items
                    .iter()
                    .map(|v| DataTableRow::new(v.id.clone(), vec![v.reg_no.clone(), v.driver_name.clone(), v.capacity.to_string(), v.route_name.clone()]))
                    .collect(),
                caption: "Vehicles".to_string(),
            }
            p { class: "muted", "Showing first 50 vehicles." }
            if can_write {
                div { class: "erp-inline-actions",
                    for v in items {
                        span { key: "{v.id}",
                            Button {
                                label: if confirm_armed() == Some(format!("vehicle:{}", v.id)) { "Click again to confirm".to_string() } else { format!("Delete {}", v.reg_no) },
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = v.id.clone();
                                    let vehicles_handle = vehicles_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        let key = format!("vehicle:{id}");
                                        if confirm_armed() != Some(key.clone()) {
                                            confirm_armed.set(Some(key));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut vehicles_handle = vehicles_handle;
                                        spawn(async move {
                                            match delete_vehicle(&cx, &id).await {
                                                Ok(_) => vehicles_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
        },
    };

    let routes_body: Element = match &*routes.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load routes: {e}" } },
        Some(Ok(items)) if items.is_empty() => {
            rsx! { p { class: "muted", "No transport routes yet." } }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("name", "Route"),
                    DataTableColumn::new("riders", "Riders"),
                    DataTableColumn::new("fee", "Fee/mo"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|r| DataTableRow::new(r.id.clone(), vec![r.name.clone(), r.rider_count.to_string(), r.fee_monthly.to_string(), if r.active { "Active".to_string() } else { "Inactive".to_string() }]))
                    .collect(),
                caption: "Transport routes".to_string(),
            }
            p { class: "muted", "Showing first 50 transport routes." }
            if can_write {
                div { class: "erp-inline-actions",
                    for r in items {
                        span { key: "{r.id}",
                            Button {
                                label: if confirm_armed() == Some(format!("route:{}", r.id)) { "Click again to confirm".to_string() } else { format!("Delete {}", r.name) },
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = r.id.clone();
                                    let routes_handle = routes_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        let key = format!("route:{id}");
                                        if confirm_armed() != Some(key.clone()) {
                                            confirm_armed.set(Some(key));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut routes_handle = routes_handle;
                                        spawn(async move {
                                            match delete_transport_route(&cx, &id).await {
                                                Ok(_) => routes_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
        },
    };

    let route_options: Vec<(String, String)> = match &*routes.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|r| (r.id.clone(), r.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let rider_route_value = rider_route();
    let rider_form_invalid = rider_route().trim().is_empty() || rider_student().trim().is_empty();

    rsx! {
        section { class: "erp-panel erp-transport",
            h2 { class: "erp-panel-title", "Transport" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: reg_no(),
                        placeholder: "New vehicle reg no.".to_string(),
                        on_input: move |v| reg_no.set(v),
                    }
                    Input {
                        value: vehicle_cap(),
                        placeholder: "Capacity (default 40)".to_string(),
                        on_input: move |v| vehicle_cap.set(v),
                    }
                    if !vehicle_cap().trim().is_empty() && vehicle_cap().trim().parse::<i32>().is_err() {
                        p { class: "error", "Capacity must be a whole number." }
                    }
                    Button {
                        label: "Add vehicle".to_string(),
                        disabled: reg_no().trim().is_empty() || (!vehicle_cap().trim().is_empty() && vehicle_cap().trim().parse::<i32>().is_err()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut vehicles_handle = vehicles_handle;
                                let (reg, cap_raw) = (reg_no().trim().to_string(), vehicle_cap().trim().to_string());
                                if !cap_raw.is_empty() && cap_raw.parse::<i32>().is_err() {
                                    msg.set(Some("Capacity must be a whole number.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let cap: i32 = if cap_raw.is_empty() { 40 } else { cap_raw.parse::<i32>().unwrap_or(40) }.max(1);
                                    match create_vehicle(&cx, &reg, cap).await {
                                        Ok(_) => {
                                            reg_no.set(String::new());
                                            vehicles_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                    Input {
                        value: route_name(),
                        placeholder: "New route name".to_string(),
                        on_input: move |v| route_name.set(v),
                    }
                    Button {
                        label: "Add route".to_string(),
                        disabled: route_name().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut routes_handle = routes_handle;
                                let n = route_name().trim().to_string();
                                spawn(async move {
                                    match create_transport_route(&cx, &n).await {
                                        Ok(_) => {
                                            route_name.set(String::new());
                                            routes_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {vehicles_body}
            h3 { class: "erp-subhead", "Routes" }
            {routes_body}
            if can_write {
                h3 { class: "erp-subhead", "Assign a rider" }
                div { class: "erp-form",
                    label { r#for: "rider-route", "Route" }
                    select {
                        id: "rider-route",
                        value: "{rider_route_value}",
                        onchange: move |evt| rider_route.set(evt.value()),
                        option { value: "", "Pick a route…" }
                        for (id, label) in route_options.iter() {
                            option { key: "{id}", value: "{id}", "{label}" }
                        }
                    }
                    Input {
                        value: rider_student(),
                        placeholder: "Student profile id (UUID)".to_string(),
                        on_input: move |v| rider_student.set(v),
                    }
                    Input {
                        value: rider_stop(),
                        placeholder: "Pickup stop (optional)".to_string(),
                        on_input: move |v| rider_stop.set(v),
                    }
                    Button {
                        label: "Assign rider".to_string(),
                        disabled: rider_form_invalid,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut routes_handle = routes_handle;
                                let (route, student, stop) = (rider_route().trim().to_string(), rider_student().trim().to_string(), rider_stop().trim().to_string());
                                if route.is_empty() || student.is_empty() {
                                    msg.set(Some("Pick a route and a student profile id.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let body = CreateAssignmentBody {
                                        student_profile_id: &student,
                                        pickup_stop: &stop,
                                    };
                                    match create_assignment(&cx, &route, &body).await {
                                        Ok(_) => {
                                            rider_student.set(String::new());
                                            rider_stop.set(String::new());
                                            msg.set(None);
                                            routes_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Assign failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
        }
    }
}

/// Hostel: blocks + allocations with gated CRUD.
#[component]
pub fn HostelPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut block_name = use_signal(String::new);
    let mut block_cap = use_signal(|| "50".to_string());
    let mut alloc_block = use_signal(String::new);
    let mut alloc_room = use_signal(String::new);
    let mut alloc_bed = use_signal(String::new);
    let mut alloc_student = use_signal(String::new);
    let mut alloc_from = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let blocks = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_hostel_blocks(&cx, 50, 0).await }
        }
    });
    let blocks_handle = blocks;
    let allocations = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_allocations(&cx, 50, 0).await }
        }
    });
    let allocations_handle = allocations;

    let blocks_body: Element = match &*blocks.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load hostel blocks: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No hostel blocks".to_string(),
                description: "Create blocks to allocate beds to boarders.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("name", "Block"),
                    DataTableColumn::new("warden", "Warden"),
                    DataTableColumn::new("occ", "Occupied"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|b| DataTableRow::new(b.id.clone(), vec![b.name.clone(), b.warden.clone(), occupancy_label(b), if b.active { "Active".to_string() } else { "Inactive".to_string() }]))
                    .collect(),
                caption: "Hostel blocks".to_string(),
            }
            p { class: "muted", "Showing first 50 hostel blocks." }
            if can_write {
                div { class: "erp-inline-actions",
                    for b in items {
                        span { key: "{b.id}",
                            Button {
                                label: if confirm_armed() == Some(b.id.clone()) { "Click again to confirm".to_string() } else { format!("Delete {}", b.name) },
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = b.id.clone();
                                    let blocks_handle = blocks_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        if confirm_armed() != Some(id.clone()) {
                                            confirm_armed.set(Some(id.clone()));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut blocks_handle = blocks_handle;
                                        spawn(async move {
                                            match delete_hostel_block(&cx, &id).await {
                                                Ok(_) => blocks_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
        },
    };

    let allocations_body: Element = match &*allocations.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load allocations: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No allocations yet".to_string(),
                description: "No allocations yet.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("room", "Room"),
                    DataTableColumn::new("bed", "Bed"),
                    DataTableColumn::new("from", "From"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|a| DataTableRow::new(a.id.clone(), vec![a.room_no.clone(), a.bed_no.clone(), a.from_date.clone(), a.status.clone()]))
                    .collect(),
                caption: "Allocations".to_string(),
            }
            p { class: "muted", "Showing first 50 allocations." }
        },
    };

    let block_options: Vec<(String, String)> = match &*blocks.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|b| (b.id.clone(), b.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let alloc_block_value = alloc_block();
    let alloc_form_invalid = alloc_block().trim().is_empty()
        || alloc_room().trim().is_empty()
        || alloc_student().trim().is_empty()
        || !is_valid_ymd(&alloc_from());

    rsx! {
        section { class: "erp-panel erp-hostel",
            h2 { class: "erp-panel-title", "Hostel" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: block_name(),
                        placeholder: "New block name".to_string(),
                        on_input: move |v| block_name.set(v),
                    }
                    Input {
                        value: block_cap(),
                        placeholder: "Capacity (default 50)".to_string(),
                        on_input: move |v| block_cap.set(v),
                    }
                    if !block_cap().trim().is_empty() && block_cap().trim().parse::<i32>().is_err() {
                        p { class: "error", "Capacity must be a whole number." }
                    }
                    Button {
                        label: "Add block".to_string(),
                        disabled: block_name().trim().is_empty() || (!block_cap().trim().is_empty() && block_cap().trim().parse::<i32>().is_err()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut blocks_handle = blocks_handle;
                                let (n, c_raw) = (block_name().trim().to_string(), block_cap().trim().to_string());
                                if !c_raw.is_empty() && c_raw.parse::<i32>().is_err() {
                                    msg.set(Some("Capacity must be a whole number.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let cap: i32 = if c_raw.is_empty() { 50 } else { c_raw.parse::<i32>().unwrap_or(50) }.max(1);
                                    match create_hostel_block(&cx, &n, cap).await {
                                        Ok(_) => {
                                            block_name.set(String::new());
                                            blocks_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {blocks_body}
            h3 { class: "erp-subhead", "Allocations" }
            if can_write {
                div { class: "erp-form",
                    label { r#for: "alloc-block", "Block" }
                    select {
                        id: "alloc-block",
                        value: "{alloc_block_value}",
                        onchange: move |evt| alloc_block.set(evt.value()),
                        option { value: "", "Pick a block…" }
                        for (id, label) in block_options.iter() {
                            option { key: "{id}", value: "{id}", "{label}" }
                        }
                    }
                    div { class: "erp-form-row",
                        Input {
                            value: alloc_room(),
                            placeholder: "Room no.".to_string(),
                            on_input: move |v| alloc_room.set(v),
                        }
                        Input {
                            value: alloc_bed(),
                            placeholder: "Bed no. (optional)".to_string(),
                            on_input: move |v| alloc_bed.set(v),
                        }
                    }
                    Input {
                        value: alloc_student(),
                        placeholder: "Student profile id (UUID)".to_string(),
                        on_input: move |v| alloc_student.set(v),
                    }
                    Input {
                        value: alloc_from(),
                        placeholder: "From date (YYYY-MM-DD)".to_string(),
                        on_input: move |v| alloc_from.set(v),
                    }
                    if !alloc_from().trim().is_empty() && !is_valid_ymd(&alloc_from()) {
                        p { class: "error", "From date must be YYYY-MM-DD." }
                    }
                    Button {
                        label: "Allocate bed".to_string(),
                        disabled: alloc_form_invalid,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut allocations_handle = allocations_handle;
                                let mut blocks_handle = blocks_handle;
                                let (b, room, bed) = (alloc_block().trim().to_string(), alloc_room().trim().to_string(), alloc_bed().trim().to_string());
                                let (student, from) = (alloc_student().trim().to_string(), alloc_from().trim().to_string());
                                if b.is_empty() || student.is_empty() || !is_valid_ymd(&from) {
                                    msg.set(Some("Pick a block, a student id and a YYYY-MM-DD date.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let body = CreateAllocationBody {
                                        block_id: &b,
                                        room_no: &room,
                                        bed_no: &bed,
                                        student_profile_id: &student,
                                        from_date: &from,
                                    };
                                    match create_allocation(&cx, &body).await {
                                        Ok(_) => {
                                            alloc_room.set(String::new());
                                            alloc_bed.set(String::new());
                                            alloc_student.set(String::new());
                                            msg.set(None);
                                            allocations_handle.restart();
                                            blocks_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Allocation failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {allocations_body}
        }
    }
}

/// Inventory: items + per-item transaction ledger with gated stock moves.
#[component]
pub fn InventoryPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let mut item_name = use_signal(String::new);
    let mut item_sku = use_signal(String::new);
    let mut selected_item = use_signal(|| None::<String>);
    let mut txn_qty = use_signal(|| "1".to_string());

    let items = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_inventory_items(&cx, limit + 1, o).await }
        }
    });
    let items_handle = items;
    let txns = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected_item();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(list_item_txns(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });
    let txns_handle = txns;

    let items_body: Element = match &*items.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load inventory: {e}" }
        },
        Some(Ok(list)) if list.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No inventory items".to_string(),
                description: "Track consumables and assets with stock counters.".to_string(),
            }
        },
        Some(Ok(list)) => {
            let has_more = list.len() as i64 > limit;
            let page_list: Vec<InventoryItemDto> =
                list.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Item"),
                        DataTableColumn::new("sku", "SKU"),
                        DataTableColumn::new("qty", "On hand"),
                        DataTableColumn::new("stock", "Stock"),
                    ],
                    rows: inventory_table_rows(&page_list),
                    caption: "Inventory".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: offset() == 0,
                        on_click: move |_| offset.set((offset() - limit).max(0)),
                    }
                    span { class: "muted", "Offset {offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| offset.set(offset() + limit),
                    }
                }
                div { class: "erp-detail-picker",
                    label { r#for: "item-detail", "Ledger for item" }
                    select {
                        id: "item-detail",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected_item.set(if v.is_empty() { None } else { Some(v) });
                        },
                        option { value: "", "Pick an item…" }
                        for it in &page_list {
                            option { key: "{it.id}", value: "{it.id}", "{it.name} ({it.sku})" }
                        }
                    }
                }
            }
        }
    };

    let txns_body: Element = match &*txns.read() {
        None => rsx! {},
        Some(None) => rsx! {},
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load ledger: {e}" } },
        Some(Some(Ok(rows))) if rows.is_empty() => {
            rsx! { p { class: "muted", "No movements recorded." } }
        }
        Some(Some(Ok(rows))) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("kind", "Kind"),
                    DataTableColumn::new("qty", "Qty"),
                    DataTableColumn::new("ref", "Ref"),
                ],
                rows: rows
                    .iter()
                    .map(|t| DataTableRow::new(t.id.clone(), vec![t.kind.clone(), t.qty.to_string(), t.ref_no.clone().unwrap_or_else(|| "—".to_string())]))
                    .collect(),
                caption: "Ledger".to_string(),
            }
        },
    };

    rsx! {
        section { class: "erp-panel erp-inventory",
            h2 { class: "erp-panel-title", "Inventory" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: item_name(),
                        placeholder: "Item name".to_string(),
                        on_input: move |v| item_name.set(v),
                    }
                    Input {
                        value: item_sku(),
                        placeholder: "SKU".to_string(),
                        on_input: move |v| item_sku.set(v),
                    }
                    Button {
                        label: "Add item".to_string(),
                        disabled: item_name().trim().is_empty() || item_sku().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut items_handle = items_handle;
                                let (n, s) = (item_name().trim().to_string(), item_sku().trim().to_string());
                                spawn(async move {
                                    match create_inventory_item(&cx, &n, &s).await {
                                        Ok(_) => {
                                            item_name.set(String::new());
                                            item_sku.set(String::new());
                                            items_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {items_body}
            if selected_item().is_some() {
                h3 { class: "erp-subhead", "Ledger" }
                if can_write {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: txn_qty(),
                            placeholder: "Qty".to_string(),
                            on_input: move |v| txn_qty.set(v),
                        }
                        if !txn_qty().trim().is_empty() && txn_qty().trim().parse::<i32>().is_err() {
                            p { class: "error", "Qty must be a whole number." }
                        }
                        Button {
                            label: "Stock in".to_string(),
                            disabled: !txn_qty().trim().is_empty() && txn_qty().trim().parse::<i32>().is_err(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut txns_handle = txns_handle;
                                    let mut items_handle = items_handle;
                                    let (id, qty_raw) = (selected_item().unwrap_or_default(), txn_qty().trim().to_string());
                                    if !qty_raw.is_empty() && qty_raw.parse::<i32>().is_err() {
                                        msg.set(Some("Qty must be a whole number.".to_string()));
                                        return;
                                    }
                                    let qty = if qty_raw.is_empty() { 1 } else { qty_raw.parse::<i32>().unwrap_or(1) }.max(1);
                                    spawn(async move {
                                        match create_item_txn(&cx, &id, "in", qty).await {
                                            Ok(_) => {
                                                txns_handle.restart();
                                                items_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Stock-in failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                        Button {
                            label: "Stock out".to_string(),
                            variant: ButtonVariant::Secondary,
                            disabled: !txn_qty().trim().is_empty() && txn_qty().trim().parse::<i32>().is_err(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut txns_handle = txns_handle;
                                    let mut items_handle = items_handle;
                                    let (id, qty_raw) = (selected_item().unwrap_or_default(), txn_qty().trim().to_string());
                                    if !qty_raw.is_empty() && qty_raw.parse::<i32>().is_err() {
                                        msg.set(Some("Qty must be a whole number.".to_string()));
                                        return;
                                    }
                                    let qty = if qty_raw.is_empty() { 1 } else { qty_raw.parse::<i32>().unwrap_or(1) }.max(1);
                                    spawn(async move {
                                        match create_item_txn(&cx, &id, "out", qty).await {
                                            Ok(_) => {
                                                txns_handle.restart();
                                                items_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Stock-out failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                {txns_body}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(title: &str, avail: i32, total: i32) -> LibraryBookDto {
        LibraryBookDto {
            id: format!("b-{title}"),
            isbn: None,
            title: title.to_string(),
            author: "Anon".to_string(),
            category: "general".to_string(),
            copies_total: total,
            copies_available: avail,
            shelf: "A1".to_string(),
            active: true,
            updated_at: String::new(),
        }
    }

    #[test]
    fn availability_and_occupancy_labels() {
        assert_eq!(availability_label(&book("X", 3, 10)), "3/10");
        let block = HostelBlockDto {
            id: "h".to_string(),
            campus_id: None,
            name: "A".to_string(),
            warden: "W".to_string(),
            capacity: 50,
            active: true,
            occupied: 12,
            updated_at: String::new(),
        };
        assert_eq!(occupancy_label(&block), "12/50");
    }

    #[test]
    fn book_rows_render_availability() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("title", "Title")],
                    rows,
                    caption: "Books".to_string(),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(app, book_table_rows(&[book("Rust", 2, 5)]));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Rust"), "got: {html}");
        assert!(html.contains("2/5"), "got: {html}");
    }

    #[test]
    fn inventory_rows_flag_low_stock() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("name", "Item")],
                    rows,
                    caption: "Inventory".to_string(),
                }
            }
        }
        let items = vec![InventoryItemDto {
            id: "i".to_string(),
            campus_id: None,
            name: "Chalk".to_string(),
            sku: "CHK-1".to_string(),
            category: "consumable".to_string(),
            qty_on_hand: 1,
            reorder_level: 10,
            unit_price: 5.0,
            active: true,
            low_stock: true,
            updated_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, inventory_table_rows(&items));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Low stock"), "got: {html}");
    }

    #[test]
    fn loan_dto_forward_compat() {
        let l: LibraryLoanDto = serde_json::from_str(r#"{"status":"issued"}"#).unwrap();
        assert_eq!(l.status, "issued");
        assert_eq!(l.fine, 0.0);
    }
}
