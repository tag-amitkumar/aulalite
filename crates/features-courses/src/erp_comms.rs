// crates/features-courses/src/erp_comms.rs
//! AulaLite ERP — communications (circulars, PTM, grievances, vault,
//! compliance reports).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_comms.rs`. Bodies stay
//! HTML strings (`body_html`) — the UI renders them as text, never raw HTML,
//! so no sanitizer is needed client-side.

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

/// Client-side RFC3339 check for PTM slot scheduling.
pub fn is_valid_rfc3339(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s.trim()).is_ok()
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct CircularDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub audience: String,
    #[serde(default)]
    pub audience_filter: serde_json::Value,
    #[serde(default)]
    pub published_by: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub is_read: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PtmSlotDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub teacher_id: String,
    #[serde(default)]
    pub slot_on: String,
    #[serde(default)]
    pub duration_mins: i32,
    #[serde(default)]
    pub capacity: i32,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub booked_count: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PtmBookingDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub slot_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub booked_by: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct GrievanceDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub ticket_no: String,
    #[serde(default)]
    pub raised_by: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub assigned_to: Option<String>,
    #[serde(default)]
    pub sla_due_on: Option<String>,
    #[serde(default)]
    pub resolved_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct GrievanceCommentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub grievance_id: String,
    #[serde(default)]
    pub author_id: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub is_internal: bool,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct VaultDocDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub owner_user_id: Option<String>,
    #[serde(default)]
    pub student_profile_id: Option<String>,
    #[serde(default)]
    pub staff_profile_id: Option<String>,
    #[serde(default)]
    pub doc_type: String,
    #[serde(default)]
    pub file_asset_id: Option<String>,
    #[serde(default)]
    pub storage_key: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub verified_by: Option<String>,
    #[serde(default)]
    pub verified_at: Option<String>,
    #[serde(default)]
    pub expires_on: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ComplianceReportDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub report_type: String,
    #[serde(default)]
    pub academic_year_id: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub generated_by: String,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub file_asset_id: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_circulars(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<CircularDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/circulars?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateCircularBody<'a> {
    pub title: &'a str,
    pub body_html: &'a str,
}

pub async fn create_circular(
    cx: &ApiContext,
    title: &str,
    body_html: &str,
) -> Result<CircularDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/circulars",
        Some(&CreateCircularBody { title, body_html }),
    )
    .await
}

pub async fn publish_circular(cx: &ApiContext, id: &str) -> Result<CircularDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/circulars/{id}/publish"),
        None::<&()>,
    )
    .await
}

pub async fn archive_circular(cx: &ApiContext, id: &str) -> Result<CircularDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/circulars/{id}/archive"),
        None::<&()>,
    )
    .await
}

pub async fn list_ptm_slots(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<PtmSlotDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/ptm-slots?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreatePtmSlotBody<'a> {
    pub title: &'a str,
    pub slot_on: &'a str,
    pub duration_mins: i32,
    pub capacity: i32,
}

pub async fn create_ptm_slot(
    cx: &ApiContext,
    body: &CreatePtmSlotBody<'_>,
) -> Result<PtmSlotDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ptm-slots", Some(body)).await
}

#[derive(serde::Serialize)]
pub struct BookPtmSlotBody<'a> {
    pub student_profile_id: &'a str,
}

pub async fn book_ptm_slot(
    cx: &ApiContext,
    slot_id: &str,
    student_profile_id: &str,
) -> Result<PtmBookingDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/ptm-slots/{slot_id}/book"),
        Some(&BookPtmSlotBody { student_profile_id }),
    )
    .await
}

pub async fn list_grievances(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<GrievanceDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/grievances?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct RaiseGrievanceBody<'a> {
    pub category: &'a str,
    pub subject: &'a str,
    pub description: &'a str,
}

pub async fn raise_grievance(
    cx: &ApiContext,
    body: &RaiseGrievanceBody<'_>,
) -> Result<GrievanceDto, ApiError> {
    fetch_json(cx, "POST", "/v1/grievances", Some(body)).await
}

#[derive(serde::Serialize)]
pub struct SetGrievanceStatusBody<'a> {
    pub status: &'a str,
}

pub async fn set_grievance_status(
    cx: &ApiContext,
    id: &str,
    status: &str,
) -> Result<GrievanceDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/grievances/{id}/status"),
        Some(&SetGrievanceStatusBody { status }),
    )
    .await
}

pub async fn list_grievance_comments(
    cx: &ApiContext,
    id: &str,
) -> Result<Vec<GrievanceCommentDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/grievances/{id}/comments"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct AddCommentBody<'a> {
    pub body: &'a str,
}

pub async fn add_grievance_comment(
    cx: &ApiContext,
    id: &str,
    body: &str,
) -> Result<GrievanceCommentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/grievances/{id}/comments"),
        Some(&AddCommentBody { body }),
    )
    .await
}

pub async fn list_vault_docs(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<VaultDocDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/vault?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct VerifyDocBody {
    pub verified: bool,
}

pub async fn verify_vault_doc(
    cx: &ApiContext,
    id: &str,
    verified: bool,
) -> Result<VaultDocDto, ApiError> {
    fetch_json(
        cx,
        "PATCH",
        &format!("/v1/vault/{id}/verify"),
        Some(&VerifyDocBody { verified }),
    )
    .await
}

pub async fn list_compliance_reports(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<ComplianceReportDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/compliance-reports?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct GenerateReportBody<'a> {
    pub report_type: &'a str,
}

pub async fn generate_compliance_report(
    cx: &ApiContext,
    report_type: &str,
) -> Result<ComplianceReportDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/compliance-reports",
        Some(&GenerateReportBody { report_type }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// "3/20" booking fill for a PTM slot.
pub fn slot_fill_label(s: &PtmSlotDto) -> String {
    format!("{}/{}", s.booked_count, s.capacity)
}

/// Next-legal grievance transitions for the action row.
///
/// Mirrors the backend `grievance_transition_ok` table exactly; offering any
/// other pair only produces a 422 when the button is clicked.
pub fn next_grievance_statuses(status: &str) -> Vec<&'static str> {
    match status {
        "open" => vec!["in_review", "closed"],
        "in_review" => vec!["open", "resolved", "closed"],
        "resolved" => vec!["closed", "reopened"],
        "closed" => vec!["reopened"],
        "reopened" => vec!["in_review", "closed"],
        _ => vec![],
    }
}

/// Grievance categories accepted by the backend `GRIEVANCE_CATEGORIES` enum.
pub const GRIEVANCE_CATEGORIES: &[&str] = &[
    "academic",
    "fees",
    "transport",
    "bullying",
    "facility",
    "other",
];

/// Compliance report types accepted by the backend `COMPLIANCE_TYPES` enum.
pub const COMPLIANCE_TYPES: &[&str] = &["udise", "aishe", "board", "gst", "audit"];

pub fn circular_table_rows(items: &[CircularDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|c| {
            DataTableRow::new(
                c.id.clone(),
                vec![
                    c.title.clone(),
                    c.audience.clone(),
                    c.status.clone(),
                    if c.is_read {
                        "Read".to_string()
                    } else {
                        "Unread".to_string()
                    },
                ],
            )
        })
        .collect()
}

pub fn grievance_table_rows(items: &[GrievanceDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|g| {
            DataTableRow::new(
                g.id.clone(),
                vec![
                    g.ticket_no.clone(),
                    g.subject.clone(),
                    g.priority.clone(),
                    g.status.clone(),
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panels
// ---------------------------------------------------------------------------

/// Circulars + PTM slots: lists, filters, gated publish/archive/create/book.
#[component]
pub fn CircularsPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut status = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut title = use_signal(String::new);
    let mut body = use_signal(String::new);
    let mut slot_title = use_signal(String::new);
    let mut slot_on = use_signal(String::new);
    let mut slot_dur = use_signal(|| "30".to_string());
    let mut slot_cap = use_signal(|| "10".to_string());
    let mut book_student = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let circulars = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st) = (offset(), status());
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                // Fetch one extra row to fix the has_more off-by-one.
                list_circulars(&cx, filter, limit + 1, o).await
            }
        }
    });
    let circulars_handle = circulars;
    let slots = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_ptm_slots(&cx, 50, 0).await }
        }
    });
    let slots_handle = slots;

    let status_filter = status();
    let circulars_body: Element = match &*circulars.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load circulars: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No circulars".to_string(),
                description: "Draft the first school-wide announcement.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<CircularDto> = items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("title", "Title"),
                        DataTableColumn::new("aud", "Audience"),
                        DataTableColumn::new("status", "Status"),
                        DataTableColumn::new("read", "Read"),
                    ],
                    rows: circular_table_rows(&page_items),
                    caption: "Circulars".to_string(),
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
                        for c in &page_items {
                            span { key: "{c.id}",
                                if c.status == "draft" {
                                    Button {
                                        label: format!("Publish {}", c.title),
                                        variant: ButtonVariant::Secondary,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let id = c.id.clone();
                                            let circulars_handle = circulars_handle;
                                            move |_| {
                                                let cx = cx.clone();
                                                let id = id.clone();
                                                let mut circulars_handle = circulars_handle;
                                                spawn(async move {
                                                    match publish_circular(&cx, &id).await {
                                                        Ok(_) => circulars_handle.restart(),
                                                        Err(e) => msg.set(Some(format!("Publish failed: {e}"))),
                                                    }
                                                });
                                            }
                                        },
                                    }
                                }
                                if c.status == "published" {
                                    Button {
                                        label: if confirm_armed() == Some(c.id.clone()) { "Click again to confirm".to_string() } else { format!("Archive {}", c.title) },
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let id = c.id.clone();
                                            let circulars_handle = circulars_handle;
                                            let mut confirm_armed = confirm_armed;
                                            move |_| {
                                                if confirm_armed() != Some(id.clone()) {
                                                    confirm_armed.set(Some(id.clone()));
                                                    return;
                                                }
                                                confirm_armed.set(None);
                                                let cx = cx.clone();
                                                let id = id.clone();
                                                let mut circulars_handle = circulars_handle;
                                                spawn(async move {
                                                    match archive_circular(&cx, &id).await {
                                                        Ok(_) => circulars_handle.restart(),
                                                        Err(e) => msg.set(Some(format!("Archive failed: {e}"))),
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

    let slots_body: Element = match &*slots.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load PTM slots: {e}" } },
        Some(Ok(items)) if items.is_empty() => {
            rsx! { p { class: "muted", "No PTM slots scheduled." } }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("title", "Slot"),
                    DataTableColumn::new("on", "On"),
                    DataTableColumn::new("fill", "Booked"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|s| DataTableRow::new(s.id.clone(), vec![s.title.clone(), s.slot_on.clone(), slot_fill_label(s), s.status.clone()]))
                    .collect(),
                caption: "PTM slots".to_string(),
            }
            p { class: "muted", "Showing first 50 PTM slots." }
            if can_write {
                div { class: "erp-inline-actions",
                    for s in items {
                        span { key: "{s.id}",
                            Button {
                                label: format!("Book {}", s.title),
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                disabled: book_student().trim().is_empty(),
                                on_click: {
                                    let cx = cx.clone();
                                    let id = s.id.clone();
                                    let slots_handle = slots_handle;
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut slots_handle = slots_handle;
                                        let student = book_student().trim().to_string();
                                        spawn(async move {
                                            match book_ptm_slot(&cx, &id, &student).await {
                                                Ok(_) => slots_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Booking failed: {e}"))),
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

    rsx! {
        section { class: "erp-panel erp-circulars",
            h2 { class: "erp-panel-title", "Circulars & PTM" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            div { class: "erp-filters",
                label { r#for: "circ-status", "Status" }
                select {
                    id: "circ-status",
                    value: "{status_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        status.set(evt.value());
                    },
                    option { value: "", "All" }
                    option { value: "draft", "Draft" }
                    option { value: "published", "Published" }
                    option { value: "archived", "Archived" }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: title(),
                            placeholder: "Circular title".to_string(),
                            on_input: move |v| title.set(v),
                        }
                        Input {
                            value: body(),
                            placeholder: "Body text".to_string(),
                            on_input: move |v| body.set(v),
                        }
                        Button {
                            label: "Save draft".to_string(),
                            disabled: title().trim().is_empty() || body().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut circulars_handle = circulars_handle;
                                    let (t, b) = (title().trim().to_string(), body().trim().to_string());
                                    spawn(async move {
                                        match create_circular(&cx, &t, &b).await {
                                            Ok(_) => {
                                                title.set(String::new());
                                                body.set(String::new());
                                                circulars_handle.restart();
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
            {circulars_body}
            h3 { class: "erp-subhead", "Parent-teacher slots" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: slot_title(),
                        placeholder: "Slot title".to_string(),
                        on_input: move |v| slot_title.set(v),
                    }
                    Input {
                        value: slot_on(),
                        placeholder: "On (RFC3339)".to_string(),
                        on_input: move |v| slot_on.set(v),
                    }
                    if !slot_on().trim().is_empty() && !is_valid_rfc3339(&slot_on()) {
                        p { class: "error", "Slot time must be RFC3339." }
                    }
                    Input {
                        value: slot_dur(),
                        placeholder: "Duration mins (default 30)".to_string(),
                        on_input: move |v| slot_dur.set(v),
                    }
                    if !slot_dur().trim().is_empty() && slot_dur().trim().parse::<i32>().is_err() {
                        p { class: "error", "Duration must be a whole number." }
                    }
                    Input {
                        value: slot_cap(),
                        placeholder: "Capacity (default 10)".to_string(),
                        on_input: move |v| slot_cap.set(v),
                    }
                    if !slot_cap().trim().is_empty() && slot_cap().trim().parse::<i32>().is_err() {
                        p { class: "error", "Capacity must be a whole number." }
                    }
                    Button {
                        label: "Add slot".to_string(),
                        disabled: slot_title().trim().is_empty() || slot_on().trim().is_empty() || !is_valid_rfc3339(&slot_on()) || (!slot_dur().trim().is_empty() && slot_dur().trim().parse::<i32>().is_err()) || (!slot_cap().trim().is_empty() && slot_cap().trim().parse::<i32>().is_err()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut slots_handle = slots_handle;
                                let (t, on, d_raw, c_raw) = (slot_title().trim().to_string(), slot_on().trim().to_string(), slot_dur().trim().to_string(), slot_cap().trim().to_string());
                                if !is_valid_rfc3339(&on) {
                                    msg.set(Some("Slot time must be RFC3339.".to_string()));
                                    return;
                                }
                                if !d_raw.is_empty() && d_raw.parse::<i32>().is_err() {
                                    msg.set(Some("Duration must be a whole number.".to_string()));
                                    return;
                                }
                                if !c_raw.is_empty() && c_raw.parse::<i32>().is_err() {
                                    msg.set(Some("Capacity must be a whole number.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let dur: i32 = if d_raw.is_empty() { 30 } else { d_raw.parse::<i32>().unwrap_or(30) }.max(1);
                                    let cap: i32 = if c_raw.is_empty() { 10 } else { c_raw.parse::<i32>().unwrap_or(10) }.max(1);
                                    let body = CreatePtmSlotBody { title: &t, slot_on: &on, duration_mins: dur, capacity: cap };
                                    match create_ptm_slot(&cx, &body).await {
                                        Ok(_) => {
                                            slot_title.set(String::new());
                                            slot_on.set(String::new());
                                            slots_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Slot failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                    Input {
                        value: book_student(),
                        placeholder: "Student id for booking".to_string(),
                        on_input: move |v| book_student.set(v),
                    }
                }
            }
            {slots_body}
        }
    }
}

/// Grievances: ticket list + status workflow + comment thread.
#[component]
pub fn GrievancesPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut status = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut subject = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut category = use_signal(|| "other".to_string());
    let mut selected = use_signal(|| None::<String>);
    let mut comment = use_signal(String::new);

    let tickets = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st) = (offset(), status());
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                // Fetch one extra row to fix the has_more off-by-one.
                list_grievances(&cx, filter, limit + 1, o).await
            }
        }
    });
    let tickets_handle = tickets;
    let comments = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => {
                        Some(list_grievance_comments(&cx, &id).await)
                    }
                    _ => None,
                }
            }
        }
    });
    let comments_handle = comments;

    let status_filter = status();
    let category_value = category();
    let tickets_body: Element = match &*tickets.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load grievances: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No grievances".to_string(),
                description: "Raise the first ticket, or clear the status filter.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<GrievanceDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("ticket", "Ticket"),
                        DataTableColumn::new("subject", "Subject"),
                        DataTableColumn::new("priority", "Priority"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows: grievance_table_rows(&page_items),
                    caption: "Grievances".to_string(),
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
                    label { r#for: "grievance-detail", "Thread for ticket" }
                    select {
                        id: "grievance-detail",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected.set(if v.is_empty() { None } else { Some(v) });
                        },
                        option { value: "", "Pick a ticket…" }
                        for g in &page_items {
                            option { key: "{g.id}", value: "{g.id}", "{g.ticket_no} — {g.subject}" }
                        }
                    }
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for g in &page_items {
                            span { key: "{g.id}",
                                for next in next_grievance_statuses(&g.status) {
                                    Button {
                                        key: "{g.id}-{next}",
                                        label: format!("{} → {}", g.ticket_no, next),
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let (id, next) = (g.id.clone(), next.to_string());
                                            let tickets_handle = tickets_handle;
                                            move |_| {
                                                let cx = cx.clone();
                                                let (id, next) = (id.clone(), next.clone());
                                                let mut tickets_handle = tickets_handle;
                                                spawn(async move {
                                                    match set_grievance_status(&cx, &id, &next).await {
                                                        Ok(_) => tickets_handle.restart(),
                                                        Err(e) => msg.set(Some(format!("Status failed: {e}"))),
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

    let comments_body: Element = match &*comments.read() {
        Some(Some(Ok(rows))) if rows.is_empty() => {
            rsx! { p { class: "muted", "No comments yet." } }
        }
        Some(Some(Ok(rows))) => rsx! {
            ul { class: "erp-timeline",
                for c in rows {
                    li { key: "{c.id}", class: "erp-timeline-item", "{c.body}" }
                }
            }
        },
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load comments: {e}" } },
        _ => rsx! {},
    };

    rsx! {
        section { class: "erp-panel erp-grievances",
            h2 { class: "erp-panel-title", "Grievances" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            div { class: "erp-filters",
                label { r#for: "grievance-status", "Status" }
                select {
                    id: "grievance-status",
                    value: "{status_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        status.set(evt.value());
                    },
                    option { value: "", "All" }
                    option { value: "open", "Open" }
                    option { value: "in_review", "In review" }
                    option { value: "resolved", "Resolved" }
                    option { value: "closed", "Closed" }
                    option { value: "reopened", "Reopened" }
                }
            }
            Card {
                div { class: "erp-form",
                    label { r#for: "grievance-category", "Category" }
                    select {
                        id: "grievance-category",
                        value: "{category_value}",
                        onchange: move |evt| category.set(evt.value()),
                        for c in GRIEVANCE_CATEGORIES {
                            option { key: "{c}", value: "{c}", "{c}" }
                        }
                    }
                    Input {
                        value: subject(),
                        placeholder: "Subject".to_string(),
                        on_input: move |v| subject.set(v),
                    }
                    Input {
                        value: description(),
                        placeholder: "Describe the issue".to_string(),
                        on_input: move |v| description.set(v),
                    }
                    Button {
                        label: "Raise ticket".to_string(),
                        disabled: subject().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut tickets_handle = tickets_handle;
                                let (s, d) = (subject().trim().to_string(), description().trim().to_string());
                                let c = category();
                                spawn(async move {
                                    let body = RaiseGrievanceBody { category: &c, subject: &s, description: &d };
                                    match raise_grievance(&cx, &body).await {
                                        Ok(_) => {
                                            subject.set(String::new());
                                            description.set(String::new());
                                            tickets_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Raise failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {tickets_body}
            if selected().is_some() {
                h3 { class: "erp-subhead", "Thread" }
                {comments_body}
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: comment(),
                        placeholder: "Add a comment…".to_string(),
                        on_input: move |v| comment.set(v),
                    }
                    Button {
                        label: "Post".to_string(),
                        disabled: comment().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut comments_handle = comments_handle;
                                let (id, text) = (selected().unwrap_or_default(), comment().trim().to_string());
                                spawn(async move {
                                    match add_grievance_comment(&cx, &id, &text).await {
                                        Ok(_) => {
                                            comment.set(String::new());
                                            comments_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Comment failed: {e}"))),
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

/// Vault + compliance reports: verification queue and report generation.
#[component]
pub fn CompliancePanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut report_type = use_signal(|| "udise".to_string());

    let docs = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_vault_docs(&cx, 50, 0).await }
        }
    });
    let docs_handle = docs;
    let reports = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_compliance_reports(&cx, 50, 0).await }
        }
    });
    let reports_handle = reports;

    let docs_body: Element = match &*docs.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load vault: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "Vault is empty".to_string(),
                description: "Registered documents appear here for verification.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("type", "Type"),
                    DataTableColumn::new("key", "Storage key"),
                    DataTableColumn::new("verified", "Verified"),
                ],
                rows: items
                    .iter()
                    .map(|d| DataTableRow::new(d.id.clone(), vec![d.doc_type.clone(), d.storage_key.clone(), if d.verified { "Yes".to_string() } else { "No".to_string() }]))
                    .collect(),
                caption: "Vault documents".to_string(),
            }
            p { class: "muted", "Showing first 50 vault documents." }
            if can_write {
                div { class: "erp-inline-actions",
                    for d in items {
                        if !d.verified {
                            span { key: "{d.id}",
                                Button {
                                    label: format!("Verify {}", d.doc_type),
                                    variant: ButtonVariant::Secondary,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = d.id.clone();
                                        let docs_handle = docs_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut docs_handle = docs_handle;
                                            spawn(async move {
                                                match verify_vault_doc(&cx, &id, true).await {
                                                    Ok(_) => docs_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Verify failed: {e}"))),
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

    let reports_body: Element = match &*reports.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load reports: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => {
            rsx! {
                EmptyState {
                    title: "No reports yet".to_string(),
                    description: "No compliance reports generated yet.".to_string(),
                }
            }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("type", "Type"),
                    DataTableColumn::new("at", "Generated"),
                ],
                rows: items
                    .iter()
                    .map(|r| DataTableRow::new(r.id.clone(), vec![r.report_type.clone(), r.generated_at.clone()]))
                    .collect(),
                caption: "Compliance reports".to_string(),
            }
            p { class: "muted", "Showing first 50 compliance reports." }
        },
    };

    let report_type_value = report_type();

    rsx! {
        section { class: "erp-panel erp-compliance",
            h2 { class: "erp-panel-title", "Vault & compliance" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            h3 { class: "erp-subhead", "Document vault" }
            {docs_body}
            h3 { class: "erp-subhead", "Compliance reports" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    label { r#for: "compliance-report-type", "Report type" }
                    select {
                        id: "compliance-report-type",
                        value: "{report_type_value}",
                        onchange: move |evt| report_type.set(evt.value()),
                        for t in COMPLIANCE_TYPES {
                            option { key: "{t}", value: "{t}", "{t}" }
                        }
                    }
                    Button {
                        label: "Generate report".to_string(),
                        disabled: report_type().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut reports_handle = reports_handle;
                                let kind = report_type().trim().to_string();
                                spawn(async move {
                                    match generate_compliance_report(&cx, &kind).await {
                                        Ok(_) => reports_handle.restart(),
                                        Err(e) => msg.set(Some(format!("Generate failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {reports_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circular(title: &str, status: &str, read: bool) -> CircularDto {
        CircularDto {
            id: format!("c-{title}"),
            tenant_id: "t".to_string(),
            title: title.to_string(),
            body_html: "hi".to_string(),
            audience: "all".to_string(),
            audience_filter: serde_json::json!({}),
            published_by: "u".to_string(),
            published_at: None,
            status: status.to_string(),
            priority: "normal".to_string(),
            is_read: read,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn slot_fill_and_grievance_transitions() {
        let s = PtmSlotDto {
            id: "p".to_string(),
            tenant_id: "t".to_string(),
            title: "PTM".to_string(),
            batch_id: None,
            teacher_id: "u".to_string(),
            slot_on: "2026-09-01T10:00:00Z".to_string(),
            duration_mins: 30,
            capacity: 10,
            location: None,
            status: "open".to_string(),
            booked_count: 3,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(slot_fill_label(&s), "3/10");
        assert!(next_grievance_statuses("open").contains(&"in_review"));
        assert!(!next_grievance_statuses("open").contains(&"resolved"));
        assert!(next_grievance_statuses("closed").contains(&"reopened"));
        assert!(next_grievance_statuses("reopened").contains(&"in_review"));
        assert!(next_grievance_statuses("bogus").is_empty());
    }

    #[test]
    fn circular_rows_render_read_state() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("title", "Title")],
                    rows,
                    caption: "Circulars".to_string(),
                }
            }
        }
        let rows = circular_table_rows(&[circular("Sports day", "published", false)]);
        let mut vdom = VirtualDom::new_with_props(app, rows);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Sports day"), "got: {html}");
        assert!(html.contains("Unread"), "got: {html}");
    }

    #[test]
    fn grievance_rows_render_ticket_and_priority() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("ticket", "Ticket")],
                    rows,
                    caption: "Grievances".to_string(),
                }
            }
        }
        let items = vec![GrievanceDto {
            id: "g".to_string(),
            tenant_id: "t".to_string(),
            ticket_no: "GR-1001".to_string(),
            raised_by: "u".to_string(),
            category: "fee".to_string(),
            subject: "Receipt".to_string(),
            description: "d".to_string(),
            priority: "high".to_string(),
            status: "open".to_string(),
            assigned_to: None,
            sla_due_on: None,
            resolved_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, grievance_table_rows(&items));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("GR-1001"), "got: {html}");
        assert!(html.contains("high"), "got: {html}");
    }

    #[test]
    fn vault_dto_forward_compat() {
        let d: VaultDocDto = serde_json::from_str(r#"{"doc_type":"tc"}"#).unwrap();
        assert_eq!(d.doc_type, "tc");
        assert!(!d.verified);
    }
}
