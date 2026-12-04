// crates/features-courses/src/erp_people.rs
//! AulaLite ERP — people (staff profiles, leave types, leaves, attendance).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_hr.rs`. Salary crosses
//! the wire as a JSON number (`f64`); everything else follows the standard
//! string-id / string-date ERP mirror shape with `#[serde(default)]`.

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

/// Client-side YYYY-MM-DD check for leave ranges and attendance dates.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

/// Staff attendance statuses the backend accepts
/// (`validate_staff_attendance_status` in `erp_hr.rs`).
pub const ATTENDANCE_STATUSES: &[&str] = &["present", "absent", "half_day", "on_leave", "holiday"];

/// Lenient Option<f64>: accepts string/number/null/missing (NUMERIC compat).
fn de_opt_money_f64<'de, D>(d: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let v: Option<serde_json::Value> =
        <Option<serde_json::Value> as serde::Deserialize>::deserialize(d)?;
    match v {
        None => Ok(None),
        Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| Error::custom("invalid decimal number")),
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<f64>().map(Some).map_err(Error::custom)
            }
        }
        Some(other) => Err(Error::custom(format!("expected decimal, got {other}"))),
    }
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StaffProfileDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub employee_code: String,
    #[serde(default)]
    pub designation: String,
    #[serde(default)]
    pub department: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub joining_date: String,
    #[serde(default)]
    pub employment_type: String,
    #[serde(deserialize_with = "de_opt_money_f64", default)]
    pub salary_monthly: Option<f64>,
    #[serde(default)]
    pub bank: serde_json::Value,
    #[serde(default)]
    pub qualifications: serde_json::Value,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LeaveTypeDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub days_per_year: i32,
    #[serde(default)]
    pub carry_forward: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LeaveDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub staff_profile_id: String,
    #[serde(default)]
    pub leave_type_id: String,
    #[serde(default)]
    pub starts_on: String,
    #[serde(default)]
    pub ends_on: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub decided_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StaffAttendanceDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub staff_profile_id: String,
    #[serde(default)]
    pub marked_on: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub marked_by: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq, Default)]
pub struct StatusCountsDto {
    #[serde(default)]
    pub present: i64,
    #[serde(default)]
    pub absent: i64,
    #[serde(default)]
    pub half_day: i64,
    #[serde(default)]
    pub on_leave: i64,
    #[serde(default)]
    pub holiday: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AttendanceSummaryDto {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub totals: StatusCountsDto,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_staff(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<StaffProfileDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/staff?{qstr}"), None::<&()>).await
}

pub async fn get_staff(cx: &ApiContext, id: &str) -> Result<StaffProfileDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/staff/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateStaffBody<'a> {
    pub user_id: &'a str,
    pub employee_code: &'a str,
    pub designation: &'a str,
    pub department: &'a str,
}

pub async fn create_staff(
    cx: &ApiContext,
    body: &CreateStaffBody<'_>,
) -> Result<StaffProfileDto, ApiError> {
    fetch_json(cx, "POST", "/v1/staff", Some(body)).await
}

pub async fn delete_staff(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/staff/{id}"), None::<&()>).await
}

pub async fn list_leave_types(cx: &ApiContext) -> Result<Vec<LeaveTypeDto>, ApiError> {
    fetch_json(cx, "GET", "/v1/leave-types", None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateLeaveTypeBody<'a> {
    pub name: &'a str,
    pub days_per_year: i32,
}

pub async fn create_leave_type(
    cx: &ApiContext,
    name: &str,
    days: i32,
) -> Result<LeaveTypeDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/leave-types",
        Some(&CreateLeaveTypeBody {
            name,
            days_per_year: days,
        }),
    )
    .await
}

pub async fn list_leaves(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<LeaveDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/leaves?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct ApplyLeaveBody<'a> {
    pub staff_profile_id: &'a str,
    pub leave_type_id: &'a str,
    pub starts_on: &'a str,
    pub ends_on: &'a str,
}

pub async fn apply_leave(cx: &ApiContext, body: &ApplyLeaveBody<'_>) -> Result<LeaveDto, ApiError> {
    fetch_json(cx, "POST", "/v1/leaves", Some(body)).await
}

#[derive(serde::Serialize)]
pub struct LeaveDecisionBody<'a> {
    pub decision: &'a str,
}

pub async fn decide_leave(cx: &ApiContext, id: &str, decision: &str) -> Result<LeaveDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/leaves/{id}/decision"),
        Some(&LeaveDecisionBody { decision }),
    )
    .await
}

pub async fn list_staff_attendance(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<StaffAttendanceDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/staff-attendance?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct MarkAttendanceBody<'a> {
    pub staff_profile_id: &'a str,
    pub marked_on: &'a str,
    pub status: &'a str,
}

pub async fn mark_staff_attendance(
    cx: &ApiContext,
    body: &MarkAttendanceBody<'_>,
) -> Result<StaffAttendanceDto, ApiError> {
    fetch_json(cx, "POST", "/v1/staff-attendance", Some(body)).await
}

pub async fn staff_attendance_summary(cx: &ApiContext) -> Result<AttendanceSummaryDto, ApiError> {
    fetch_json(cx, "GET", "/v1/staff-attendance/summary", None::<&()>).await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

pub fn staff_label(s: &StaffProfileDto) -> String {
    format!("{} · {}", s.employee_code, s.designation)
}

pub fn staff_table_rows(items: &[StaffProfileDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|s| {
            DataTableRow::new(
                s.id.clone(),
                vec![
                    staff_label(s),
                    s.department.clone(),
                    s.employment_type.clone(),
                    s.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn leave_table_rows(items: &[LeaveDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|l| {
            DataTableRow::new(
                l.id.clone(),
                vec![
                    format!("{} → {}", l.starts_on, l.ends_on),
                    l.reason.clone(),
                    l.status.clone(),
                ],
            )
        })
        .collect()
}

/// Summary totals row for the attendance KPI strip. Pure/SSR-testable.
pub fn attendance_totals_text(t: &StatusCountsDto) -> String {
    format!(
        "{} present · {} absent · {} half-day · {} on leave · {} holiday",
        t.present, t.absent, t.half_day, t.on_leave, t.holiday
    )
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Staff hub: directory + detail + gated create/delete, leave types, leave
/// inbox with apply + approve/reject, attendance log + mark form + summary
/// strip.
#[component]
pub fn StaffPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut status = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut user_id = use_signal(String::new);
    let mut emp_code = use_signal(String::new);
    let mut designation = use_signal(String::new);
    let mut department = use_signal(String::new);
    let mut selected = use_signal(|| None::<String>);
    let mut leave_status = use_signal(String::new);
    let mut lt_name = use_signal(String::new);
    let mut lt_days = use_signal(|| "12".to_string());
    let mut leave_staff = use_signal(String::new);
    let mut leave_type = use_signal(String::new);
    let mut leave_from = use_signal(String::new);
    let mut leave_to = use_signal(String::new);
    let mut att_staff = use_signal(String::new);
    let mut att_on = use_signal(String::new);
    let mut att_status = use_signal(|| "present".to_string());
    let confirm_armed = use_signal(|| None::<String>);

    let staff = use_resource({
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
                list_staff(&cx, filter, limit + 1, o).await
            }
        }
    });
    let staff_handle = staff;
    let detail = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(get_staff(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });
    let leave_types = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_leave_types(&cx).await }
        }
    });
    let leave_types_handle = leave_types;
    let leaves = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let st = leave_status();
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                list_leaves(&cx, filter, 50, 0).await
            }
        }
    });
    let leaves_handle = leaves;
    let attendance = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_staff_attendance(&cx, 50, 0).await }
        }
    });
    let summary = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { staff_attendance_summary(&cx).await }
        }
    });
    let attendance_handle = attendance;
    let summary_handle = summary;

    let status_filter = status();
    let staff_body: Element = match &*staff.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load staff: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No staff profiles".to_string(),
                description: "Create a staff profile for each employee user.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<StaffProfileDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("who", "Staff"),
                        DataTableColumn::new("dept", "Department"),
                        DataTableColumn::new("type", "Employment"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows: staff_table_rows(&page_items),
                    caption: "Staff".to_string(),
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
                    label { r#for: "staff-detail", "Staff detail" }
                    select {
                        id: "staff-detail",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected.set(if v.is_empty() { None } else { Some(v) });
                        },
                        option { value: "", "Pick a staff member…" }
                        for s in &page_items {
                            option { key: "{s.id}", value: "{s.id}", "{staff_label(s)}" }
                        }
                    }
                }
            }
        }
    };

    let detail_body: Element = match &*detail.read() {
        Some(Some(Ok(s))) => {
            let armed = confirm_armed() == Some(s.id.clone());
            rsx! {
            Card {
                div { class: "erp-detail",
                    h3 { "{staff_label(s)}" }
                    p { class: "muted",
                        "Department: {s.department} · Joined {s.joining_date} · Status {s.status}" }
                    if can_write {
                        Button {
                            label: if armed { "Click again to confirm".to_string() } else { "Remove profile".to_string() },
                            variant: ButtonVariant::Destructive,
                            size: ButtonSize::Sm,
                            on_click: {
                                let cx = cx.clone();
                                let id = s.id.clone();
                                let staff_handle = staff_handle;
                                let mut confirm_armed = confirm_armed;
                                move |_| {
                                    if confirm_armed() != Some(id.clone()) {
                                        confirm_armed.set(Some(id.clone()));
                                        return;
                                    }
                                    confirm_armed.set(None);
                                    let cx = cx.clone();
                                    let id = id.clone();
                                    let mut staff_handle = staff_handle;
                                    spawn(async move {
                                        match delete_staff(&cx, &id).await {
                                            Ok(_) => {
                                                selected.set(None);
                                                staff_handle.restart();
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
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load staff detail: {e}" } },
        _ => rsx! {},
    };

    let leave_status_filter = leave_status();
    let leaves_body: Element = match &*leaves.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load leaves: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! { p { class: "muted", "No leave requests." } },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("range", "Range"),
                    DataTableColumn::new("reason", "Reason"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: leave_table_rows(items),
                caption: "Leave requests".to_string(),
            }
            p { class: "muted", "Showing first 50 leave requests." }
            if can_write {
                div { class: "erp-inline-actions",
                    for l in items {
                        if l.status == "pending" {
                            span { key: "{l.id}",
                                Button {
                                    label: format!("Approve {}", l.starts_on),
                                    variant: ButtonVariant::Secondary,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = l.id.clone();
                                        let leaves_handle = leaves_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut leaves_handle = leaves_handle;
                                            spawn(async move {
                                                match decide_leave(&cx, &id, "approved").await {
                                                    Ok(_) => leaves_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Decision failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                                Button {
                                    label: format!("Reject {}", l.starts_on),
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = l.id.clone();
                                        let leaves_handle = leaves_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut leaves_handle = leaves_handle;
                                            spawn(async move {
                                                match decide_leave(&cx, &id, "rejected").await {
                                                    Ok(_) => leaves_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Decision failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                                Button {
                                    label: format!("Cancel {}", l.starts_on),
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = l.id.clone();
                                        let leaves_handle = leaves_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut leaves_handle = leaves_handle;
                                            spawn(async move {
                                                match decide_leave(&cx, &id, "cancelled").await {
                                                    Ok(_) => leaves_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Decision failed: {e}"))),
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

    let attendance_body: Element = match &*attendance.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load attendance: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => {
            rsx! {
                EmptyState {
                    title: "No attendance yet".to_string(),
                    description: "No attendance marked yet.".to_string(),
                }
            }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("on", "Date"),
                    DataTableColumn::new("status", "Status"),
                    DataTableColumn::new("notes", "Notes"),
                ],
                rows: items
                    .iter()
                    .map(|a| {
                        DataTableRow::new(
                            a.id.clone(),
                            vec![
                                a.marked_on.clone(),
                                a.status.clone(),
                                a.notes.clone().unwrap_or_else(|| "—".to_string()),
                            ],
                        )
                    })
                    .collect(),
                caption: "Staff attendance".to_string(),
            }
            p { class: "muted", "Showing first 50 attendance rows." }
        },
    };

    let summary_body: Element = match &*summary.read() {
        Some(Ok(s)) => rsx! { p { class: "muted", "{attendance_totals_text(&s.totals)}" } },
        _ => rsx! {},
    };

    let leave_types_body: Element = match &*leave_types.read() {
        None => rsx! { SkeletonLine { width: "50%".to_string() } },
        Some(Err(_)) => rsx! { p { class: "muted", "Leave types couldn't be loaded." } },
        Some(Ok(items)) => rsx! {
            ul { class: "erp-chip-list",
                for t in items {
                    li { key: "{t.id}", class: "erp-chip", "{t.name} ({t.days_per_year}/yr)" }
                }
            }
        },
    };

    // Pickers for the leave-apply and attendance-mark forms.
    let staff_options: Vec<(String, String)> = match &*staff.read() {
        Some(Ok(items)) => items
            .iter()
            .take(limit as usize)
            .map(|s| (s.id.clone(), staff_label(s)))
            .collect(),
        _ => Vec::new(),
    };
    let leave_type_options: Vec<(String, String)> = match &*leave_types.read() {
        Some(Ok(items)) => items
            .iter()
            .filter(|t| t.active)
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let leave_staff_value = leave_staff();
    let leave_type_value = leave_type();
    let att_staff_value = att_staff();
    let att_status_value = att_status();
    let leave_form_invalid = leave_staff().trim().is_empty()
        || leave_type().trim().is_empty()
        || !is_valid_ymd(&leave_from())
        || !is_valid_ymd(&leave_to());
    let att_form_invalid = att_staff().trim().is_empty() || !is_valid_ymd(&att_on());

    rsx! {
        section { class: "erp-panel erp-staff",
            h2 { class: "erp-panel-title", "Staff & HR" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            div { class: "erp-filters",
                label { r#for: "staff-status", "Status" }
                select {
                    id: "staff-status",
                    value: "{status_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        status.set(evt.value());
                    },
                    option { value: "", "All" }
                    option { value: "active", "Active" }
                    option { value: "on_leave", "On leave" }
                    option { value: "exited", "Exited" }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: user_id(),
                            placeholder: "User id".to_string(),
                            on_input: move |v| user_id.set(v),
                        }
                        Input {
                            value: emp_code(),
                            placeholder: "Employee code".to_string(),
                            on_input: move |v| emp_code.set(v),
                        }
                        Input {
                            value: designation(),
                            placeholder: "Designation".to_string(),
                            on_input: move |v| designation.set(v),
                        }
                        Input {
                            value: department(),
                            placeholder: "Department".to_string(),
                            on_input: move |v| department.set(v),
                        }
                        Button {
                            label: "Add staff profile".to_string(),
                            disabled: user_id().trim().is_empty() || emp_code().trim().is_empty() || designation().trim().is_empty() || department().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut staff_handle = staff_handle;
                                    let (u, e, d, dept) = (user_id().trim().to_string(), emp_code().trim().to_string(), designation().trim().to_string(), department().trim().to_string());
                                    spawn(async move {
                                        let body = CreateStaffBody { user_id: &u, employee_code: &e, designation: &d, department: &dept };
                                        match create_staff(&cx, &body).await {
                                            Ok(_) => {
                                                user_id.set(String::new());
                                                emp_code.set(String::new());
                                                designation.set(String::new());
                                                department.set(String::new());
                                                staff_handle.restart();
                                            }
                                            Err(err) => msg.set(Some(format!("Create failed: {err}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {staff_body}
            {detail_body}
            h3 { class: "erp-subhead", "Leave types" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: lt_name(),
                        placeholder: "New leave type".to_string(),
                        on_input: move |v| lt_name.set(v),
                    }
                    Input {
                        value: lt_days(),
                        placeholder: "Days/yr (default 12)".to_string(),
                        on_input: move |v| lt_days.set(v),
                    }
                    if !lt_days().trim().is_empty() && lt_days().trim().parse::<i32>().is_err() {
                        p { class: "error", "Days must be a whole number." }
                    }
                    Button {
                        label: "Add leave type".to_string(),
                        disabled: lt_name().trim().is_empty() || (!lt_days().trim().is_empty() && lt_days().trim().parse::<i32>().is_err()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut leave_types_handle = leave_types_handle;
                                let (n, d_raw) = (lt_name().trim().to_string(), lt_days().trim().to_string());
                                spawn(async move {
                                    let days: i32 = if d_raw.is_empty() {
                                        12
                                    } else {
                                        match d_raw.parse() {
                                            Ok(v) => v,
                                            Err(_) => {
                                                msg.set(Some("Days must be a whole number.".to_string()));
                                                return;
                                            }
                                        }
                                    };
                                    match create_leave_type(&cx, &n, days).await {
                                        Ok(_) => {
                                            lt_name.set(String::new());
                                            leave_types_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Leave type failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {leave_types_body}
            h3 { class: "erp-subhead", "Leave inbox" }
            div { class: "erp-filters",
                label { r#for: "leave-status", "Status" }
                select {
                    id: "leave-status",
                    value: "{leave_status_filter}",
                    onchange: move |evt| leave_status.set(evt.value()),
                    option { value: "", "All" }
                    option { value: "pending", "Pending" }
                    option { value: "approved", "Approved" }
                    option { value: "rejected", "Rejected" }
                    option { value: "cancelled", "Cancelled" }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        label { r#for: "leave-staff", "Staff" }
                        select {
                            id: "leave-staff",
                            value: "{leave_staff_value}",
                            onchange: move |evt| leave_staff.set(evt.value()),
                            option { value: "", "Pick a staff member…" }
                            for (id, label) in staff_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        label { r#for: "leave-type", "Leave type" }
                        select {
                            id: "leave-type",
                            value: "{leave_type_value}",
                            onchange: move |evt| leave_type.set(evt.value()),
                            option { value: "", "Pick a leave type…" }
                            for (id, label) in leave_type_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        div { class: "erp-form-row",
                            Input {
                                value: leave_from(),
                                placeholder: "Starts on (YYYY-MM-DD)".to_string(),
                                on_input: move |v| leave_from.set(v),
                            }
                            Input {
                                value: leave_to(),
                                placeholder: "Ends on (YYYY-MM-DD)".to_string(),
                                on_input: move |v| leave_to.set(v),
                            }
                        }
                        if !leave_from().trim().is_empty() && !is_valid_ymd(&leave_from()) {
                            p { class: "error", "Starts date must be YYYY-MM-DD." }
                        }
                        if !leave_to().trim().is_empty() && !is_valid_ymd(&leave_to()) {
                            p { class: "error", "Ends date must be YYYY-MM-DD." }
                        }
                        Button {
                            label: "Apply for leave".to_string(),
                            disabled: leave_form_invalid,
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut leaves_handle = leaves_handle;
                                    let (sid, tid) = (leave_staff().trim().to_string(), leave_type().trim().to_string());
                                    let (from, to) = (leave_from().trim().to_string(), leave_to().trim().to_string());
                                    if sid.is_empty() || tid.is_empty() || !is_valid_ymd(&from) || !is_valid_ymd(&to) {
                                        msg.set(Some("Pick a staff member, a leave type and YYYY-MM-DD dates.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let body = ApplyLeaveBody {
                                            staff_profile_id: &sid,
                                            leave_type_id: &tid,
                                            starts_on: &from,
                                            ends_on: &to,
                                        };
                                        match apply_leave(&cx, &body).await {
                                            Ok(_) => {
                                                leave_from.set(String::new());
                                                leave_to.set(String::new());
                                                msg.set(None);
                                                leaves_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Leave apply failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {leaves_body}
            h3 { class: "erp-subhead", "Attendance" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        label { r#for: "att-staff", "Staff" }
                        select {
                            id: "att-staff",
                            value: "{att_staff_value}",
                            onchange: move |evt| att_staff.set(evt.value()),
                            option { value: "", "Pick a staff member…" }
                            for (id, label) in staff_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        label { r#for: "att-status", "Status" }
                        select {
                            id: "att-status",
                            value: "{att_status_value}",
                            onchange: move |evt| att_status.set(evt.value()),
                            for s in ATTENDANCE_STATUSES {
                                option { key: "{s}", value: "{s}", "{s}" }
                            }
                        }
                        Input {
                            value: att_on(),
                            placeholder: "Marked on (YYYY-MM-DD)".to_string(),
                            on_input: move |v| att_on.set(v),
                        }
                        if !att_on().trim().is_empty() && !is_valid_ymd(&att_on()) {
                            p { class: "error", "Marked-on date must be YYYY-MM-DD." }
                        }
                        Button {
                            label: "Mark attendance".to_string(),
                            disabled: att_form_invalid,
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut attendance_handle = attendance_handle;
                                    let mut summary_handle = summary_handle;
                                    let (sid, on) = (att_staff().trim().to_string(), att_on().trim().to_string());
                                    let st = att_status().trim().to_string();
                                    if sid.is_empty() || !is_valid_ymd(&on) {
                                        msg.set(Some("Pick a staff member and a YYYY-MM-DD date.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let body = MarkAttendanceBody {
                                            staff_profile_id: &sid,
                                            marked_on: &on,
                                            status: &st,
                                        };
                                        match mark_staff_attendance(&cx, &body).await {
                                            Ok(_) => {
                                                msg.set(None);
                                                attendance_handle.restart();
                                                summary_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Mark failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {summary_body}
            {attendance_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staff(code: &str, status: &str) -> StaffProfileDto {
        StaffProfileDto {
            id: format!("s-{code}"),
            tenant_id: "t".to_string(),
            user_id: "u".to_string(),
            employee_code: code.to_string(),
            designation: "Teacher".to_string(),
            department: "Science".to_string(),
            campus_id: None,
            joining_date: "2024-06-01".to_string(),
            employment_type: "full_time".to_string(),
            salary_monthly: None,
            bank: serde_json::json!({}),
            qualifications: serde_json::json!({}),
            status: status.to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn staff_label_combines_code_and_designation() {
        assert_eq!(staff_label(&staff("EMP-1", "active")), "EMP-1 · Teacher");
    }

    #[test]
    fn staff_rows_render_directory() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("who", "Staff")],
                    rows,
                    caption: "Staff".to_string(),
                }
            }
        }
        let mut vdom =
            VirtualDom::new_with_props(app, staff_table_rows(&[staff("EMP-2", "active")]));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("EMP-2"), "got: {html}");
    }

    #[test]
    fn attendance_totals_summarize_counts() {
        let t = StatusCountsDto {
            present: 20,
            absent: 2,
            half_day: 1,
            on_leave: 3,
            holiday: 0,
        };
        assert_eq!(
            attendance_totals_text(&t),
            "20 present · 2 absent · 1 half-day · 3 on leave · 0 holiday"
        );
    }

    #[test]
    fn staff_dto_forward_compat() {
        let s: StaffProfileDto = serde_json::from_str(r#"{"employee_code":"E1"}"#).unwrap();
        assert_eq!(s.employee_code, "E1");
        assert!(s.salary_monthly.is_none());
    }
}
