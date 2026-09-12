// crates/features-courses/src/erp_admissions.rs
//! AulaLite ERP — admissions (leads, follow-ups, applications, students).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_admissions.rs`. Stages,
//! statuses, ids, and dates are strings; free-form `guardian` / `address` /
//! `form_data` payloads stay `serde_json::Value` so the UI never breaks on a
//! new backend field.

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

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AdmissionLeadDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub applicant_name: String,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub dob: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub program_id: Option<String>,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub counsellor_id: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub next_followup_on: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LeadFollowupDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub lead_id: String,
    #[serde(default)]
    pub author_id: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub next_followup_on: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ApplicationDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub lead_id: Option<String>,
    #[serde(default)]
    pub application_no: String,
    #[serde(default)]
    pub applicant_name: String,
    #[serde(default)]
    pub dob: Option<String>,
    #[serde(default)]
    pub program_id: String,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub form_data: serde_json::Value,
    #[serde(default)]
    pub documents: serde_json::Value,
    #[serde(default)]
    pub applied_at: String,
    #[serde(default)]
    pub decided_at: Option<String>,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StudentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub admission_no: String,
    #[serde(default)]
    pub roll_no: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub program_id: String,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub admission_date: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub blood_group: Option<String>,
    #[serde(default)]
    pub guardian: serde_json::Value,
    #[serde(default)]
    pub address: serde_json::Value,
    #[serde(default)]
    pub previous_school: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub user_display_name: Option<String>,
    #[serde(default)]
    pub user_email: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct StudentDocumentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub doc_type: String,
    #[serde(default)]
    pub file_asset_id: Option<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub verified_by: Option<String>,
    #[serde(default)]
    pub verified_at: Option<String>,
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

pub async fn list_leads(
    cx: &ApiContext,
    stage: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<AdmissionLeadDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = stage.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&stage={}", q(s)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/admission-leads?{qstr}"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateLeadBody<'a> {
    pub applicant_name: &'a str,
    pub phone: Option<&'a str>,
    pub email: Option<&'a str>,
    pub academic_year_id: &'a str,
    pub notes: Option<&'a str>,
}

pub async fn create_lead(
    cx: &ApiContext,
    body: &CreateLeadBody<'_>,
) -> Result<AdmissionLeadDto, ApiError> {
    fetch_json(cx, "POST", "/v1/admission-leads", Some(body)).await
}

#[derive(serde::Serialize)]
pub struct PatchLeadBody<'a> {
    pub stage: Option<&'a str>,
}

pub async fn patch_lead_stage(
    cx: &ApiContext,
    id: &str,
    stage: &str,
) -> Result<AdmissionLeadDto, ApiError> {
    fetch_json(
        cx,
        "PATCH",
        &format!("/v1/admission-leads/{id}"),
        Some(&PatchLeadBody { stage: Some(stage) }),
    )
    .await
}

pub async fn list_followups(
    cx: &ApiContext,
    lead_id: &str,
) -> Result<Vec<LeadFollowupDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/admission-leads/{lead_id}/followups?{}", page(50, 0)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateFollowupBody<'a> {
    pub note: &'a str,
}

pub async fn create_followup(
    cx: &ApiContext,
    lead_id: &str,
    note: &str,
) -> Result<LeadFollowupDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/admission-leads/{lead_id}/followups"),
        Some(&CreateFollowupBody { note }),
    )
    .await
}

pub async fn list_applications(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ApplicationDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/applications?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct DecideApplicationBody<'a> {
    pub decision: &'a str,
    pub note: Option<&'a str>,
}

pub async fn decide_application(
    cx: &ApiContext,
    id: &str,
    decision: &str,
) -> Result<ApplicationDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/applications/{id}/decision"),
        Some(&DecideApplicationBody {
            decision,
            note: None,
        }),
    )
    .await
}

#[derive(serde::Serialize, Default)]
pub struct ConvertApplicationBody<'a> {
    /// Existing account to convert. The backend requires exactly one of
    /// `user_id` / `email`; sending neither is a 422.
    pub user_id: Option<&'a str>,
    pub email: Option<&'a str>,
    pub admission_no: Option<&'a str>,
}

pub async fn convert_application(
    cx: &ApiContext,
    id: &str,
    body: &ConvertApplicationBody<'_>,
) -> Result<StudentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/applications/{id}/convert"),
        Some(body),
    )
    .await
}

pub async fn list_students(
    cx: &ApiContext,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<StudentDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = search.filter(|s| !s.trim().is_empty()) {
        qstr.push_str(&format!("&search={}", q(s.trim())));
    }
    fetch_json(cx, "GET", &format!("/v1/students?{qstr}"), None::<&()>).await
}

pub async fn get_student(cx: &ApiContext, id: &str) -> Result<StudentDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/students/{id}"), None::<&()>).await
}

pub async fn list_student_documents(
    cx: &ApiContext,
    student_id: &str,
) -> Result<Vec<StudentDocumentDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/students/{student_id}/documents"),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Human label for a lead stage enum.
pub fn stage_label(stage: &str) -> String {
    match stage {
        "new" => "New".to_string(),
        "contacted" => "Contacted".to_string(),
        "visited" => "Visited".to_string(),
        "applied" => "Applied".to_string(),
        "enrolled" => "Enrolled".to_string(),
        "lost" => "Lost".to_string(),
        other => {
            let spaced = other.replace('_', " ");
            let mut chars = spaced.chars();
            match chars.next() {
                Some(f) => f.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Next-legal decision buttons for an application status (mirrors the backend
/// `apply_decision` transitions loosely: offers precede acceptance).
pub fn next_decisions(status: &str) -> Vec<&'static str> {
    match status {
        "submitted" | "under_review" => vec!["offer", "reject", "withdraw"],
        "offered" => vec!["accept", "reject", "withdraw"],
        "accepted" => vec!["withdraw"],
        _ => vec![],
    }
}

/// Split the convert-to-student identity box into the backend's two fields.
///
/// The backend needs exactly one of `user_id` / `email`, so anything that
/// looks like an address (contains `@`) is sent as `email` and everything else
/// as `user_id`. A blank box yields `(None, None)` — the caller must keep the
/// Convert button disabled in that case.
pub fn split_convert_identity(raw: &str) -> (Option<String>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        (None, None)
    } else if trimmed.contains('@') {
        (None, Some(trimmed.to_string()))
    } else {
        (Some(trimmed.to_string()), None)
    }
}

/// Forward stage transitions for a lead in the enquiry funnel.
pub fn next_stages(stage: &str) -> Vec<&'static str> {
    match stage {
        "new" => vec!["contacted", "lost"],
        "contacted" => vec!["visited", "lost"],
        "visited" => vec!["applied", "lost"],
        "applied" => vec!["enrolled", "lost"],
        "lost" => vec!["new"],
        _ => vec![],
    }
}

pub fn lead_table_columns() -> Vec<DataTableColumn> {
    vec![
        DataTableColumn::new("name", "Applicant"),
        DataTableColumn::new("contact", "Contact"),
        DataTableColumn::new("stage", "Stage"),
        DataTableColumn::new("followup", "Next follow-up"),
    ]
}

pub fn lead_table_rows(items: &[AdmissionLeadDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|l| {
            let contact = l
                .phone
                .clone()
                .or(l.email.clone())
                .unwrap_or_else(|| "—".to_string());
            DataTableRow::new(
                l.id.clone(),
                vec![
                    l.applicant_name.clone(),
                    contact,
                    stage_label(&l.stage),
                    l.next_followup_on
                        .clone()
                        .unwrap_or_else(|| "—".to_string()),
                ],
            )
        })
        .collect()
}

pub fn student_table_rows(items: &[StudentDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|s| {
            let name = s
                .user_display_name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| s.user_email.clone());
            DataTableRow::new(
                s.id.clone(),
                vec![
                    name,
                    s.admission_no.clone(),
                    s.roll_no.clone().unwrap_or_else(|| "—".to_string()),
                    s.status.clone(),
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panels
// ---------------------------------------------------------------------------

/// Admission leads: funnel list + stage filter + gated create + gated
/// advance-stage actions + follow-up thread for the selected lead.
#[component]
pub fn AdmissionsPanel(can_write: bool, academic_year_id: String) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut stage = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut phone = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut selected = use_signal(|| None::<String>);
    let mut followup_note = use_signal(String::new);

    let leads = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st) = (offset(), stage());
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                // Fetch one extra row to fix the has_more off-by-one.
                list_leads(&cx, filter, limit + 1, o).await
            }
        }
    });
    let leads_handle = leads;

    let followups = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(list_followups(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });
    let followups_handle = followups;

    let stage_filter = stage();
    let leads_body: Element = match &*leads.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load leads: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No leads in this view".to_string(),
                description: "Add the first enquiry, or clear the stage filter.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<AdmissionLeadDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: lead_table_columns(),
                    rows: lead_table_rows(&page_items),
                    caption: "Admission leads".to_string(),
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
                    label { r#for: "lead-detail", "Follow-ups for lead" }
                    select {
                        id: "lead-detail",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected.set(if v.is_empty() { None } else { Some(v) });
                        },
                        option { value: "", "Pick a lead…" }
                        for l in &page_items {
                            option { key: "{l.id}", value: "{l.id}", "{l.applicant_name} — {stage_label(&l.stage)}" }
                        }
                    }
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for l in &page_items {
                            span { key: "{l.id}",
                                for next in next_stages(&l.stage) {
                                    Button {
                                        key: "{l.id}-{next}",
                                        label: format!("{}: → {}", l.applicant_name, next),
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let (id, next) = (l.id.clone(), next.to_string());
                                        let leads_handle = leads_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let (id, next) = (id.clone(), next.clone());
                                            let mut leads_handle = leads_handle;
                                            spawn(async move {
                                                match patch_lead_stage(&cx, &id, &next).await {
                                                    Ok(_) => leads_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Stage update failed: {e}"))),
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

    let followups_body: Element = match &*followups.read() {
        Some(Some(Ok(rows))) if rows.is_empty() => rsx! {
            EmptyState {
                title: "No follow-ups yet".to_string(),
                description: "No follow-ups recorded for this lead yet.".to_string(),
            }
        },
        Some(Some(Ok(rows))) => rsx! {
            ul { class: "erp-timeline",
                for f in rows {
                    li { key: "{f.id}", class: "erp-timeline-item",
                        strong { "{f.channel}" }
                        span { " — {f.note}" }
                    }
                }
            }
            p { class: "muted", "Showing first 50 follow-ups for this lead." }
        },
        Some(Some(Err(e))) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load follow-ups: {e}" }
        },
        _ => rsx! {},
    };

    rsx! {
        section { class: "erp-panel erp-admissions",
            h2 { class: "erp-panel-title", "Admission leads" }
            div { class: "erp-filters",
                label { r#for: "lead-stage", "Stage" }
                select {
                    id: "lead-stage",
                    value: "{stage_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        stage.set(evt.value());
                    },
                    option { value: "", "All stages" }
                    option { value: "new", "New" }
                    option { value: "contacted", "Contacted" }
                    option { value: "visited", "Visited" }
                    option { value: "applied", "Applied" }
                    option { value: "enrolled", "Enrolled" }
                    option { value: "lost", "Lost" }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: name(),
                            placeholder: "Applicant name".to_string(),
                            on_input: move |v| name.set(v),
                        }
                        Input {
                            value: phone(),
                            placeholder: "Phone (optional)".to_string(),
                            on_input: move |v| phone.set(v),
                        }
                        Button {
                            label: "Add lead".to_string(),
                            disabled: name().trim().is_empty() || academic_year_id.trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                let leads_handle = leads_handle;
                                let year = academic_year_id.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut leads_handle = leads_handle;
                                    let year = year.clone();
                                    let (n, p) = (name().trim().to_string(), phone().trim().to_string());
                                    spawn(async move {
                                        let body = CreateLeadBody {
                                            applicant_name: &n,
                                            phone: if p.is_empty() { None } else { Some(p.as_str()) },
                                            email: None,
                                            academic_year_id: &year,
                                            notes: None,
                                        };
                                        match create_lead(&cx, &body).await {
                                            Ok(_) => {
                                                name.set(String::new());
                                                phone.set(String::new());
                                                msg.set(None);
                                                leads_handle.restart();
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
            {leads_body}
            if selected().is_some() {
                h3 { class: "erp-subhead", "Follow-ups" }
                {followups_body}
                if can_write {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: followup_note(),
                            placeholder: "Add a follow-up note…".to_string(),
                            on_input: move |v| followup_note.set(v),
                        }
                        Button {
                            label: "Log follow-up".to_string(),
                            disabled: followup_note().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut followups_handle = followups_handle;
                                    let (id, note) = (selected().unwrap_or_default(), followup_note().trim().to_string());
                                    spawn(async move {
                                        match create_followup(&cx, &id, &note).await {
                                            Ok(_) => {
                                                followup_note.set(String::new());
                                                followups_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Follow-up failed: {e}"))),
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

/// Applications + students: decision workflow, convert-to-student, search.
#[component]
pub fn StudentsPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut status = use_signal(String::new);
    let mut search = use_signal(String::new);
    let mut applied_search = use_signal(String::new);
    let mut msg = use_signal(|| None::<String>);
    let mut convert_msg = use_signal(|| None::<String>);
    let mut convert_identity = use_signal(String::new);
    let mut student_id = use_signal(String::new);
    let mut applied_student_id = use_signal(String::new);

    let apps = use_resource({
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
                list_applications(&cx, filter, limit + 1, o).await
            }
        }
    });
    let apps_handle = apps;
    let students = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let qq = applied_search();
            let qq = qq.clone();
            async move {
                // Only send a search filter once the user typed 2+ chars (or
                // cleared it); the Lookup button commits the draft input.
                let filter = {
                    let t = qq.trim();
                    if t.len() >= 2 {
                        Some(t)
                    } else {
                        None
                    }
                };
                list_students(&cx, filter, 50, 0).await
            }
        }
    });
    let students_handle = students;
    let student_detail = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = applied_student_id();
            let id = id.trim().to_string();
            async move {
                if id.len() < 8 {
                    None
                } else {
                    Some(get_student(&cx, &id).await)
                }
            }
        }
    });

    let status_filter = status();
    let apps_body: Element = match &*apps.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load applications: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No applications".to_string(),
                description: "Applications appear here once leads apply.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<ApplicationDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("no", "No."),
                        DataTableColumn::new("name", "Applicant"),
                        DataTableColumn::new("status", "Status"),
                        DataTableColumn::new("applied", "Applied"),
                    ],
                    rows: page_items
                        .iter()
                        .map(|a| {
                            DataTableRow::new(
                                a.id.clone(),
                                vec![
                                    a.application_no.clone(),
                                    a.applicant_name.clone(),
                                    a.status.clone(),
                                    a.applied_at.clone(),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Applications".to_string(),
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
                        for a in &page_items {
                            span { key: "{a.id}",
                                for d in next_decisions(&a.status) {
                                    Button {
                                        key: "{a.id}-{d}",
                                        label: format!("{}: {}", a.application_no, d),
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let (id, d) = (a.id.clone(), d.to_string());
                                            let apps_handle = apps_handle;
                                            move |_| {
                                                let cx = cx.clone();
                                                let (id, d) = (id.clone(), d.clone());
                                                let mut apps_handle = apps_handle;
                                                spawn(async move {
                                                    match decide_application(&cx, &id, &d).await {
                                                        Ok(_) => apps_handle.restart(),
                                                        Err(e) => msg.set(Some(format!("Decision failed: {e}"))),
                                                    }
                                                });
                                            }
                                        },
                                    }
                                }
                                // The backend rejects a convert for any other
                                // status with 409 `application_not_accepted`.
                                if a.status == "accepted" {
                                    Button {
                                        label: format!("Convert {}", a.application_no),
                                        variant: ButtonVariant::Secondary,
                                        size: ButtonSize::Sm,
                                        disabled: convert_identity().trim().is_empty(),
                                        on_click: {
                                            let cx = cx.clone();
                                            let id = a.id.clone();
                                            let apps_handle = apps_handle;
                                            let students_handle = students_handle;
                                            move |_| {
                                                let cx = cx.clone();
                                                let id = id.clone();
                                                let mut apps_handle = apps_handle;
                                                let mut students_handle = students_handle;
                                                let (uid, email) = split_convert_identity(&convert_identity());
                                                spawn(async move {
                                                    let body = ConvertApplicationBody {
                                                        user_id: uid.as_deref(),
                                                        email: email.as_deref(),
                                                        admission_no: None,
                                                    };
                                                    match convert_application(&cx, &id, &body).await {
                                                        Ok(s) => {
                                                            convert_msg.set(Some(format!(
                                                                "Converted to student {} ({})",
                                                                s.admission_no, s.id
                                                            )));
                                                            apps_handle.restart();
                                                            students_handle.restart();
                                                        }
                                                        Err(e) => convert_msg.set(Some(format!(
                                                            "Convert failed: {e}"
                                                        ))),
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

    let students_body: Element = match &*students.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load students: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No students match." }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("name", "Student"),
                    DataTableColumn::new("adm", "Admission no."),
                    DataTableColumn::new("roll", "Roll no."),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: student_table_rows(items),
                caption: "Students".to_string(),
            }
            p { class: "muted", "Showing first 50 students — use search for more." }
        },
    };

    let detail_body: Element = match &*student_detail.read() {
        Some(Some(Ok(s))) => rsx! {
            Card {
                div { class: "erp-detail",
                    h3 { "{s.user_display_name.clone().unwrap_or_else(|| s.user_email.clone())}" }
                    p { class: "muted",
                        "Admission {s.admission_no} · Status {s.status} · Category {s.category.clone().unwrap_or_else(|| \"—\".to_string())}" }
                    p { class: "muted",
                        "Previous school: {s.previous_school.clone().unwrap_or_else(|| \"—\".to_string())}" }
                }
            }
        },
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load student: {e}" } },
        _ => rsx! {},
    };

    rsx! {
        section { class: "erp-panel erp-students",
            h2 { class: "erp-panel-title", "Applications & students" }
            div { class: "erp-filters",
                label { r#for: "app-status", "Status" }
                select {
                    id: "app-status",
                    value: "{status_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        status.set(evt.value());
                    },
                    option { value: "", "All" }
                    option { value: "submitted", "Submitted" }
                    option { value: "under_review", "Under review" }
                    option { value: "offered", "Offered" }
                    option { value: "accepted", "Accepted" }
                    option { value: "rejected", "Rejected" }
                    option { value: "withdrawn", "Withdrawn" }
                }
            }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if let Some(m) = convert_msg() {
                p { class: "muted", "{m}" }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: convert_identity(),
                        placeholder: "Convert as: account email or user id".to_string(),
                        on_input: move |v| convert_identity.set(v),
                    }
                    span { class: "muted",
                        "Needed before Convert — the student account must already exist." }
                }
            }
            {apps_body}
            h3 { class: "erp-subhead", "Students" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: search(),
                    placeholder: "Search students (2+ chars)…".to_string(),
                    on_input: move |v| search.set(v),
                }
                Button {
                    label: "Lookup".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: {
                        let t = search().trim().to_string();
                        !t.is_empty() && t.len() < 2
                    },
                    on_click: move |_| applied_search.set(search().trim().to_string()),
                }
            }
            {students_body}
            h3 { class: "erp-subhead", "Student detail" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: student_id(),
                    placeholder: "Student profile id (UUID)".to_string(),
                    on_input: move |v| student_id.set(v),
                }
                Button {
                    label: "Lookup".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: student_id().trim().len() < 8,
                    on_click: move |_| applied_student_id.set(student_id().trim().to_string()),
                }
            }
            {detail_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lead(name: &str, stage: &str) -> AdmissionLeadDto {
        AdmissionLeadDto {
            id: format!("lead-{name}"),
            tenant_id: "t".to_string(),
            applicant_name: name.to_string(),
            gender: None,
            dob: None,
            phone: Some("999".to_string()),
            email: None,
            source: "walkin".to_string(),
            program_id: None,
            academic_year_id: "y".to_string(),
            stage: stage.to_string(),
            counsellor_id: None,
            notes: None,
            next_followup_on: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn stage_labels_cover_known_stages() {
        assert_eq!(stage_label("new"), "New");
        assert_eq!(stage_label("contacted"), "Contacted");
        assert_eq!(stage_label("custom_stage"), "Custom stage");
    }

    #[test]
    fn next_decisions_follow_pipeline() {
        assert!(next_decisions("submitted").contains(&"offer"));
        assert!(next_decisions("offered").contains(&"accept"));
        assert!(next_decisions("rejected").is_empty());
    }

    #[test]
    fn convert_identity_routes_email_and_user_id() {
        assert_eq!(split_convert_identity("  "), (None, None));
        assert_eq!(
            split_convert_identity(" ada@example.com "),
            (None, Some("ada@example.com".to_string()))
        );
        assert_eq!(
            split_convert_identity("0b6b9e4e-1f1a-4b0e-9d9f-2b4d6e8a1c33"),
            (
                Some("0b6b9e4e-1f1a-4b0e-9d9f-2b4d6e8a1c33".to_string()),
                None
            )
        );
    }

    #[test]
    fn lead_rows_render_contact_fallback() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: lead_table_columns(),
                    rows,
                    caption: "Leads".to_string(),
                }
            }
        }
        let rows = lead_table_rows(&[lead("Aarav", "new")]);
        let mut vdom = VirtualDom::new_with_props(app, rows);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Aarav"), "got: {html}");
        assert!(html.contains("New"), "got: {html}");
    }

    #[test]
    fn lead_dto_forward_compat() {
        let l: AdmissionLeadDto =
            serde_json::from_str(r#"{"applicant_name":"Z","stage":"new"}"#).unwrap();
        assert_eq!(l.applicant_name, "Z");
        assert!(l.phone.is_none());
    }
}
