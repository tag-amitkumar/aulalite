// crates/features-courses/src/erp_foundation.rs
//! AulaLite ERP — foundation (campuses, academic years, terms, programs, batches).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_foundation.rs`. All ids
//! and timestamps cross the wire as strings (Uuid / RFC3339 / NaiveDate), so
//! the mirrors use `String` with `#[serde(default)]` for forward-compat: an
//! older backend that omits a new field still decodes.
//!
//! Panels follow the project-wide four-state UX (loading skeletons, error,
//! empty, loaded `DataTable`) and gate every write affordance behind
//! `can_write` — the shell computes it from `UserContext` (org-manage) and
//! the backend remains authoritative.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// Shared tiny helpers (no new deps)
// ---------------------------------------------------------------------------

/// Percent-encode a query value (tiny, no new dep).
#[allow(dead_code)]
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

/// Client-side YYYY-MM-DD check (chrono is already a dep). Used for inline
/// validation messages without silent fallbacks.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct CampusDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub principal: Option<String>,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AcademicYearDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub starts_on: String,
    #[serde(default)]
    pub ends_on: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TermDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub starts_on: String,
    #[serde(default)]
    pub ends_on: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ProgramDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub duration_months: i32,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct BatchDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub program_id: String,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub campus_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub room: Option<String>,
    #[serde(default)]
    pub capacity: i32,
    #[serde(default)]
    pub class_teacher_id: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub enrollment_count: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers (limit/offset pagination, same shape as the backend)
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_campuses(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<CampusDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/campuses?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn get_campus(cx: &ApiContext, id: &str) -> Result<CampusDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/campuses/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateCampusBody<'a> {
    pub name: &'a str,
    pub code: &'a str,
}

pub async fn create_campus(cx: &ApiContext, name: &str, code: &str) -> Result<CampusDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/campuses",
        Some(&CreateCampusBody { name, code }),
    )
    .await
}

pub async fn delete_campus(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/campuses/{id}"), None::<&()>).await
}

pub async fn list_academic_years(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<AcademicYearDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/academic-years?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateYearBody<'a> {
    pub name: &'a str,
    pub starts_on: &'a str,
    pub ends_on: &'a str,
}

pub async fn create_academic_year(
    cx: &ApiContext,
    name: &str,
    starts_on: &str,
    ends_on: &str,
) -> Result<AcademicYearDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/academic-years",
        Some(&CreateYearBody {
            name,
            starts_on,
            ends_on,
        }),
    )
    .await
}

#[derive(serde::Serialize)]
pub struct SetCurrentYearBody<'a> {
    pub id: &'a str,
}

/// The backend answers with the updated year (`Json<AcademicYearDto>`), so this
/// must decode into the DTO — deserializing into `()` fails with a decode error
/// even though the write committed.
pub async fn set_current_year(cx: &ApiContext, id: &str) -> Result<AcademicYearDto, ApiError> {
    fetch_json(
        cx,
        "PUT",
        "/v1/academic-years/current",
        Some(&SetCurrentYearBody { id }),
    )
    .await
}

pub async fn list_terms(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<TermDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/terms?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn list_terms_for_year(cx: &ApiContext, year_id: &str) -> Result<Vec<TermDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/academic-years/{year_id}/terms"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateTermBody<'a> {
    pub academic_year_id: &'a str,
    pub name: &'a str,
    pub starts_on: &'a str,
    pub ends_on: &'a str,
}

pub async fn create_term(cx: &ApiContext, body: &CreateTermBody<'_>) -> Result<TermDto, ApiError> {
    fetch_json(cx, "POST", "/v1/terms", Some(body)).await
}

pub async fn list_programs(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<ProgramDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/programs?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateProgramBody<'a> {
    pub name: &'a str,
    pub code: &'a str,
    pub level: &'a str,
    pub duration_months: i32,
}

pub async fn create_program(
    cx: &ApiContext,
    body: &CreateProgramBody<'_>,
) -> Result<ProgramDto, ApiError> {
    fetch_json(cx, "POST", "/v1/programs", Some(body)).await
}

pub async fn list_batches(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<BatchDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/batches?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn delete_batch(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/batches/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateBatchBody<'a> {
    pub program_id: &'a str,
    pub academic_year_id: &'a str,
    pub campus_id: &'a str,
    pub name: &'a str,
    pub capacity: i32,
}

pub async fn create_batch(
    cx: &ApiContext,
    body: &CreateBatchBody<'_>,
) -> Result<BatchDto, ApiError> {
    fetch_json(cx, "POST", "/v1/batches", Some(body)).await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Short "8-char" id for dense table cells; falls back to the raw value.
pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Active/main flag chips rendered as plain text for table cells.
pub fn campus_flags(c: &CampusDto) -> String {
    let mut flags = Vec::new();
    if c.is_main {
        flags.push("Main");
    }
    flags.push(if c.active { "Active" } else { "Inactive" });
    flags.join(" · ")
}

pub fn campus_table_rows(items: &[CampusDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|c| {
            DataTableRow::new(
                c.id.clone(),
                vec![
                    c.name.clone(),
                    c.code.clone(),
                    c.principal.clone().unwrap_or_else(|| "—".to_string()),
                    campus_flags(c),
                ],
            )
        })
        .collect()
}

pub fn campus_table_columns() -> Vec<DataTableColumn> {
    vec![
        DataTableColumn::new("name", "Campus"),
        DataTableColumn::new("code", "Code"),
        DataTableColumn::new("principal", "Principal"),
        DataTableColumn::new("flags", "Status"),
    ]
}

pub fn year_table_rows(items: &[AcademicYearDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|y| {
            DataTableRow::new(
                y.id.clone(),
                vec![
                    y.name.clone(),
                    format!("{} → {}", y.starts_on, y.ends_on),
                    if y.is_current {
                        "Current".to_string()
                    } else {
                        y.status.clone()
                    },
                ],
            )
        })
        .collect()
}

pub fn batch_table_rows(items: &[BatchDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|b| {
            DataTableRow::new(
                b.id.clone(),
                vec![
                    b.name.clone(),
                    b.enrollment_count.to_string(),
                    format!("cap {}", b.capacity),
                    if b.active {
                        "Active".to_string()
                    } else {
                        "Inactive".to_string()
                    },
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panels
// ---------------------------------------------------------------------------

/// Campuses: list + pager + gated create form + detail card.
#[component]
pub fn CampusesPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut name = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut selected = use_signal(|| None::<String>);
    let confirm_armed = use_signal(|| None::<String>);

    let list = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_campuses(&cx, limit + 1, o).await }
        }
    });
    let list_handle = list;

    let detail = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(get_campus(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });

    let body: Element = match &*list.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load campuses: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No campuses yet".to_string(),
                description: "Create the main campus to start structuring the school.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<CampusDto> = items.iter().take(limit as usize).cloned().collect();
            let rows = campus_table_rows(&page_items);
            let columns = campus_table_columns();
            let opts: Vec<(String, String)> = page_items
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect();
            rsx! {
                DataTable { columns, rows, caption: "Campuses".to_string() }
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
                if !opts.is_empty() {
                    div { class: "erp-detail-picker",
                        label { r#for: "campus-detail", "Campus detail" }
                        select {
                            id: "campus-detail",
                            onchange: move |evt| selected.set(Some(evt.value())),
                            option { value: "", "Pick a campus…" }
                            for (id, label) in &opts {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                    }
                }
            }
        }
    };

    let detail_body: Element = match &*detail.read() {
        Some(Some(Ok(c))) => {
            let armed = confirm_armed() == Some(c.id.clone());
            rsx! {
                Card {
                    div { class: "erp-detail",
                        h3 { "{c.name} ({c.code})" }
                        p { class: "muted",
                            "Principal: {c.principal.clone().unwrap_or_else(|| \"—\".to_string())} · {campus_flags(c)}" }
                        p { class: "muted",
                            "Address: {c.address.clone().unwrap_or_else(|| \"—\".to_string())} · Phone: {c.phone.clone().unwrap_or_else(|| \"—\".to_string())}" }
                        if can_write {
                            Button {
                                label: if armed { "Click again to confirm".to_string() } else { "Delete campus".to_string() },
                                variant: ButtonVariant::Destructive,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = c.id.clone();
                                    let list_handle = list_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        if confirm_armed() != Some(id.clone()) {
                                            confirm_armed.set(Some(id.clone()));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut list_handle = list_handle;
                                        spawn(async move {
                                            match delete_campus(&cx, &id).await {
                                                Ok(_) => {
                                                    selected.set(None);
                                                    list_handle.restart();
                                                }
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
        Some(Some(Err(e))) => rsx! {
            p { class: "error", "Couldn't load campus detail: {e}" }
        },
        _ => rsx! {},
    };

    rsx! {
        section { class: "erp-panel erp-campuses",
            h2 { class: "erp-panel-title", "Campuses" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: name(),
                            placeholder: "Campus name".to_string(),
                            on_input: move |v| name.set(v),
                        }
                        Input {
                            value: code(),
                            placeholder: "Code (e.g. MAIN)".to_string(),
                            on_input: move |v| code.set(v),
                        }
                        Button {
                            label: "Add campus".to_string(),
                            disabled: name().trim().is_empty() || code().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                let list_handle = list_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut list_handle = list_handle;
                                    let (n, c) = (name().trim().to_string(), code().trim().to_string());
                                    spawn(async move {
                                        match create_campus(&cx, &n, &c).await {
                                            Ok(_) => {
                                                name.set(String::new());
                                                code.set(String::new());
                                                msg.set(None);
                                                list_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                        if let Some(m) = msg() {
                            p { class: "error", "{m}" }
                        }
                    }
                }
            }
            {body}
            {detail_body}
        }
    }
}

/// Academic years + terms: list + pager + gated create + set-current.
#[component]
pub fn YearsPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut name = use_signal(String::new);
    let mut starts_on = use_signal(String::new);
    let mut ends_on = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut term_year = use_signal(String::new);
    let mut term_name = use_signal(String::new);
    let mut term_starts_on = use_signal(String::new);
    let mut term_ends_on = use_signal(String::new);

    let list = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_academic_years(&cx, limit + 1, o).await }
        }
    });
    let list_handle = list;
    let terms = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            // Read inside the closure so the resource re-runs when the picker
            // changes (dioxus-hooks only subscribes to signals read here).
            let year_filter = term_year();
            async move {
                let year_filter = year_filter.trim().to_string();
                if year_filter.is_empty() {
                    list_terms(&cx, 50, 0).await
                } else {
                    list_terms_for_year(&cx, &year_filter).await
                }
            }
        }
    });
    let terms_handle = terms;

    let body: Element = match &*list.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load academic years: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No academic years yet".to_string(),
                description: "Create an academic year (e.g. 2026–27) to anchor terms and batches.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<AcademicYearDto> =
                items.iter().take(limit as usize).cloned().collect();
            let rows = year_table_rows(&page_items);
            let columns = vec![
                DataTableColumn::new("name", "Year"),
                DataTableColumn::new("range", "Range"),
                DataTableColumn::new("status", "Status"),
            ];
            rsx! {
                DataTable { columns, rows, caption: "Academic years".to_string() }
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
                        for y in &page_items {
                            if !y.is_current {
                                span { key: "{y.id}",
                                    Button {
                                        label: format!("Set current: {}", y.name),
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let id = y.id.clone();
                                            let list_handle = list_handle;
                                            move |_| {
                                                let cx = cx.clone();
                                                let id = id.clone();
                                                let mut list_handle = list_handle;
                                                spawn(async move {
                                                    match set_current_year(&cx, &id).await {
                                                        Ok(_) => list_handle.restart(),
                                                        Err(e) => msg.set(Some(format!("Set-current failed: {e}"))),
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
        }
    };

    let terms_body: Element = match &*terms.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(_)) => rsx! { p { class: "muted", "Terms couldn't be loaded." } },
        Some(Ok(rows)) if rows.is_empty() => rsx! {
            p { class: "muted", "No terms yet." }
        },
        Some(Ok(rows)) => {
            let trows: Vec<DataTableRow> = rows
                .iter()
                .map(|t| {
                    DataTableRow::new(
                        t.id.clone(),
                        vec![
                            t.name.clone(),
                            format!("{} → {}", t.starts_on, t.ends_on),
                            if t.is_current {
                                "Current".to_string()
                            } else {
                                "—".to_string()
                            },
                        ],
                    )
                })
                .collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Term"),
                        DataTableColumn::new("range", "Range"),
                        DataTableColumn::new("current", "Current"),
                    ],
                    rows: trows,
                    caption: "Terms".to_string(),
                }
                p { class: "muted", "Showing first 50 terms." }
            }
        }
    };

    // Year picker options for the terms filter + create form.
    let year_options: Vec<(String, String)> = match &*list.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|y| (y.id.clone(), y.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let term_year_value = term_year();
    let term_form_invalid = term_year().trim().is_empty()
        || term_name().trim().is_empty()
        || !is_valid_ymd(&term_starts_on())
        || !is_valid_ymd(&term_ends_on());

    rsx! {
        section { class: "erp-panel erp-years",
            h2 { class: "erp-panel-title", "Academic years & terms" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: name(),
                            placeholder: "Year name (e.g. 2026–27)".to_string(),
                            on_input: move |v| name.set(v),
                        }
                        Input {
                            value: starts_on(),
                            placeholder: "Starts on (YYYY-MM-DD)".to_string(),
                            on_input: move |v| starts_on.set(v),
                        }
                        if !starts_on().trim().is_empty() && !is_valid_ymd(&starts_on()) {
                            p { class: "error", "Starts date must be YYYY-MM-DD." }
                        }
                        Input {
                            value: ends_on(),
                            placeholder: "Ends on (YYYY-MM-DD)".to_string(),
                            on_input: move |v| ends_on.set(v),
                        }
                        if !ends_on().trim().is_empty() && !is_valid_ymd(&ends_on()) {
                            p { class: "error", "Ends date must be YYYY-MM-DD." }
                        }
                        Button {
                            label: "Add year".to_string(),
                            disabled: name().trim().is_empty() || starts_on().trim().is_empty() || ends_on().trim().is_empty() || !is_valid_ymd(&starts_on()) || !is_valid_ymd(&ends_on()),
                            on_click: {
                                let cx = cx.clone();
                                let list_handle = list_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut list_handle = list_handle;
                                    let (n, s, e) = (name().trim().to_string(), starts_on().trim().to_string(), ends_on().trim().to_string());
                                    if !is_valid_ymd(&s) || !is_valid_ymd(&e) {
                                        msg.set(Some("Dates must be YYYY-MM-DD.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        match create_academic_year(&cx, &n, &s, &e).await {
                                            Ok(_) => {
                                                name.set(String::new());
                                                starts_on.set(String::new());
                                                ends_on.set(String::new());
                                                msg.set(None);
                                                list_handle.restart();
                                            }
                                            Err(err) => msg.set(Some(format!("Create failed: {err}"))),
                                        }
                                    });
                                }
                            },
                        }
                        if let Some(m) = msg() {
                            p { class: "error", "{m}" }
                        }
                    }
                }
            }
            {body}
            h3 { class: "erp-subhead", "Terms" }
            div { class: "erp-filters",
                label { r#for: "term-year", "Academic year" }
                select {
                    id: "term-year",
                    value: "{term_year_value}",
                    onchange: move |evt| term_year.set(evt.value()),
                    option { value: "", "All years" }
                    for (id, label) in year_options.iter() {
                        option { key: "{id}", value: "{id}", "{label}" }
                    }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: term_name(),
                            placeholder: "Term name (e.g. Term 1)".to_string(),
                            on_input: move |v| term_name.set(v),
                        }
                        Input {
                            value: term_starts_on(),
                            placeholder: "Starts on (YYYY-MM-DD)".to_string(),
                            on_input: move |v| term_starts_on.set(v),
                        }
                        if !term_starts_on().trim().is_empty() && !is_valid_ymd(&term_starts_on()) {
                            p { class: "error", "Starts date must be YYYY-MM-DD." }
                        }
                        Input {
                            value: term_ends_on(),
                            placeholder: "Ends on (YYYY-MM-DD)".to_string(),
                            on_input: move |v| term_ends_on.set(v),
                        }
                        if !term_ends_on().trim().is_empty() && !is_valid_ymd(&term_ends_on()) {
                            p { class: "error", "Ends date must be YYYY-MM-DD." }
                        }
                        if term_year().trim().is_empty() {
                            p { class: "muted", "Pick an academic year above to add a term." }
                        }
                        Button {
                            label: "Add term".to_string(),
                            disabled: term_form_invalid,
                            on_click: {
                                let cx = cx.clone();
                                let terms_handle = terms_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut terms_handle = terms_handle;
                                    let (y, n) = (term_year().trim().to_string(), term_name().trim().to_string());
                                    let (s, e) = (term_starts_on().trim().to_string(), term_ends_on().trim().to_string());
                                    if y.is_empty() || !is_valid_ymd(&s) || !is_valid_ymd(&e) {
                                        msg.set(Some("Pick a year and use YYYY-MM-DD dates.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let body = CreateTermBody {
                                            academic_year_id: &y,
                                            name: &n,
                                            starts_on: &s,
                                            ends_on: &e,
                                        };
                                        match create_term(&cx, &body).await {
                                            Ok(_) => {
                                                term_name.set(String::new());
                                                term_starts_on.set(String::new());
                                                term_ends_on.set(String::new());
                                                msg.set(None);
                                                terms_handle.restart();
                                            }
                                            Err(err) => msg.set(Some(format!("Term create failed: {err}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {terms_body}
        }
    }
}

/// Programs + batches: lists + pagers + gated create forms.
#[component]
pub fn ProgramsPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut pname = use_signal(String::new);
    let mut pcode = use_signal(String::new);
    let mut pdur = use_signal(|| "12".to_string());
    let mut msg = use_signal(|| None::<String>);
    let confirm_armed = use_signal(|| None::<String>);
    let mut bname = use_signal(String::new);
    let mut bprogram = use_signal(String::new);
    let mut byear = use_signal(String::new);
    let mut bcampus = use_signal(String::new);
    let mut bcap = use_signal(|| "60".to_string());

    let programs = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_programs(&cx, limit + 1, o).await }
        }
    });
    let programs_handle = programs;
    let batches = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_batches(&cx, 50, 0).await }
        }
    });
    let batches_handle = batches;
    // Pickers for the batch create form.
    let years = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_academic_years(&cx, 100, 0).await }
        }
    });
    let campuses = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_campuses(&cx, 100, 0).await }
        }
    });

    let programs_body: Element = match &*programs.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load programs: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No programs yet".to_string(),
                description: "Programs group batches by course of study (e.g. Grade 10 Science).".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<ProgramDto> = items.iter().take(limit as usize).cloned().collect();
            let rows: Vec<DataTableRow> = page_items
                .iter()
                .map(|p| {
                    DataTableRow::new(
                        p.id.clone(),
                        vec![
                            p.name.clone(),
                            p.code.clone(),
                            p.level.clone(),
                            format!("{} mo", p.duration_months),
                            if p.active {
                                "Active".to_string()
                            } else {
                                "Inactive".to_string()
                            },
                        ],
                    )
                })
                .collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Program"),
                        DataTableColumn::new("code", "Code"),
                        DataTableColumn::new("level", "Level"),
                        DataTableColumn::new("dur", "Duration"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows,
                    caption: "Programs".to_string(),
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
            }
        }
    };

    let batches_body: Element = match &*batches.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load batches: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No batches yet." }
        },
        Some(Ok(items)) => {
            let rows = batch_table_rows(items);
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Batch"),
                        DataTableColumn::new("enrolled", "Enrolled"),
                        DataTableColumn::new("cap", "Capacity"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows,
                    caption: "Batches".to_string(),
                }
                p { class: "muted", "Showing first 50 batches." }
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
                                        let batches_handle = batches_handle;
                                        let mut confirm_armed = confirm_armed;
                                        move |_| {
                                            if confirm_armed() != Some(id.clone()) {
                                                confirm_armed.set(Some(id.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut batches_handle = batches_handle;
                                            spawn(async move {
                                                match delete_batch(&cx, &id).await {
                                                    Ok(_) => batches_handle.restart(),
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

    let program_options: Vec<(String, String)> = match &*programs.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let year_options: Vec<(String, String)> = match &*years.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|y| (y.id.clone(), y.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let campus_options: Vec<(String, String)> = match &*campuses.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let bprogram_value = bprogram();
    let byear_value = byear();
    let bcampus_value = bcampus();
    let batch_cap_invalid = !bcap().trim().is_empty() && bcap().trim().parse::<i32>().is_err();
    let batch_form_invalid = bname().trim().is_empty()
        || bprogram().trim().is_empty()
        || byear().trim().is_empty()
        || bcampus().trim().is_empty()
        || batch_cap_invalid;

    rsx! {
        section { class: "erp-panel erp-programs",
            h2 { class: "erp-panel-title", "Programs & batches" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: pname(),
                            placeholder: "Program name".to_string(),
                            on_input: move |v| pname.set(v),
                        }
                        Input {
                            value: pcode(),
                            placeholder: "Code".to_string(),
                            on_input: move |v| pcode.set(v),
                        }
                        Input {
                            value: pdur(),
                            placeholder: "Duration months (default 12)".to_string(),
                            on_input: move |v| pdur.set(v),
                        }
                        if !pdur().trim().is_empty() && pdur().trim().parse::<i32>().is_err() {
                            p { class: "error", "Duration must be a whole number." }
                        }
                        Button {
                            label: "Add program".to_string(),
                            disabled: pname().trim().is_empty() || pcode().trim().is_empty() || (!pdur().trim().is_empty() && pdur().trim().parse::<i32>().is_err()),
                            on_click: {
                                let cx = cx.clone();
                                let programs_handle = programs_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut programs_handle = programs_handle;
                                    let (n, c, d_raw) = (pname().trim().to_string(), pcode().trim().to_string(), pdur().trim().to_string());
                                    spawn(async move {
                                        let dur: i32 = if d_raw.is_empty() {
                                            12
                                        } else {
                                            match d_raw.parse() {
                                                Ok(v) => v,
                                                Err(_) => {
                                                    msg.set(Some("Duration must be a whole number.".to_string()));
                                                    return;
                                                }
                                            }
                                        };
                                        let body = CreateProgramBody { name: &n, code: &c, level: "school", duration_months: dur };
                                        match create_program(&cx, &body).await {
                                            Ok(_) => {
                                                pname.set(String::new());
                                                pcode.set(String::new());
                                                msg.set(None);
                                                programs_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                        if let Some(m) = msg() {
                            p { class: "error", "{m}" }
                        }
                    }
                }
            }
            {programs_body}
            h3 { class: "erp-subhead", "Batches" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        label { r#for: "batch-program", "Program" }
                        select {
                            id: "batch-program",
                            value: "{bprogram_value}",
                            onchange: move |evt| bprogram.set(evt.value()),
                            option { value: "", "Pick a program…" }
                            for (id, label) in program_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        label { r#for: "batch-year", "Academic year" }
                        select {
                            id: "batch-year",
                            value: "{byear_value}",
                            onchange: move |evt| byear.set(evt.value()),
                            option { value: "", "Pick a year…" }
                            for (id, label) in year_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        label { r#for: "batch-campus", "Campus" }
                        select {
                            id: "batch-campus",
                            value: "{bcampus_value}",
                            onchange: move |evt| bcampus.set(evt.value()),
                            option { value: "", "Pick a campus…" }
                            for (id, label) in campus_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        Input {
                            value: bname(),
                            placeholder: "Batch name (e.g. Grade 10-A)".to_string(),
                            on_input: move |v| bname.set(v),
                        }
                        Input {
                            value: bcap(),
                            placeholder: "Capacity (default 60)".to_string(),
                            on_input: move |v| bcap.set(v),
                        }
                        if batch_cap_invalid {
                            p { class: "error", "Capacity must be a whole number." }
                        }
                        Button {
                            label: "Add batch".to_string(),
                            disabled: batch_form_invalid,
                            on_click: {
                                let cx = cx.clone();
                                let batches_handle = batches_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut batches_handle = batches_handle;
                                    let (p, y, c) = (bprogram().trim().to_string(), byear().trim().to_string(), bcampus().trim().to_string());
                                    let n = bname().trim().to_string();
                                    let cap_raw = bcap().trim().to_string();
                                    let cap: i32 = if cap_raw.is_empty() {
                                        60
                                    } else {
                                        match cap_raw.parse() {
                                            Ok(v) => v,
                                            Err(_) => {
                                                msg.set(Some("Capacity must be a whole number.".to_string()));
                                                return;
                                            }
                                        }
                                    };
                                    spawn(async move {
                                        let body = CreateBatchBody {
                                            program_id: &p,
                                            academic_year_id: &y,
                                            campus_id: &c,
                                            name: &n,
                                            capacity: cap,
                                        };
                                        match create_batch(&cx, &body).await {
                                            Ok(_) => {
                                                bname.set(String::new());
                                                msg.set(None);
                                                batches_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Batch create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {batches_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn campus(name: &str, main: bool, active: bool) -> CampusDto {
        CampusDto {
            id: format!("campus-{name}"),
            tenant_id: "t1".to_string(),
            name: name.to_string(),
            code: name.to_uppercase(),
            address: None,
            phone: None,
            principal: Some("A. Principal".to_string()),
            is_main: main,
            active,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn campus_flags_combine_main_and_status() {
        assert_eq!(campus_flags(&campus("a", true, true)), "Main · Active");
        assert_eq!(campus_flags(&campus("b", false, false)), "Inactive");
    }

    #[test]
    fn campus_table_rows_render_names_and_flags() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            let columns = campus_table_columns();
            rsx! { DataTable { columns, rows, caption: "Campuses".to_string() } }
        }
        let rows = campus_table_rows(&[campus("north", true, true)]);
        let mut vdom = VirtualDom::new_with_props(app, rows);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-data-table"), "table missing: {html}");
        assert!(html.contains("north"), "got: {html}");
        assert!(html.contains("Main"), "got: {html}");
    }

    #[test]
    fn year_rows_mark_current_year() {
        let years = vec![AcademicYearDto {
            id: "y1".to_string(),
            tenant_id: "t".to_string(),
            name: "2026–27".to_string(),
            starts_on: "2026-04-01".to_string(),
            ends_on: "2027-03-31".to_string(),
            is_current: true,
            status: "active".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let rows = year_table_rows(&years);
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("name", "Year")],
                    rows,
                    caption: "Years".to_string(),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(app, rows);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Current"), "got: {html}");
    }

    #[test]
    fn short_id_truncates_long_ids() {
        assert_eq!(short_id("0123456789abcdef"), "01234567");
        assert_eq!(short_id("abc"), "abc");
    }

    #[test]
    fn campus_dto_forward_compat_missing_fields() {
        let c: CampusDto = serde_json::from_str(r#"{"name":"North"}"#).unwrap();
        assert_eq!(c.name, "North");
        assert!(!c.is_main);
        assert!(c.principal.is_none());
    }
}
