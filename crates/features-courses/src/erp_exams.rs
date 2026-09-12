// crates/features-courses/src/erp_exams.rs
//! AulaLite ERP — exams (exam events, papers, bulk marks, report cards).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_exams.rs`. Marks and
//! totals are plain `f64` on the JSON API (the backend converts NUMERIC via
//! string round-trip), so the mirrors use `f64` / `Option<f64>` directly.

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

/// Lenient Option<f64>: accepts string/number/null/missing.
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
pub struct ExamDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub academic_year_id: Option<String>,
    #[serde(default)]
    pub term_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub starts_on: String,
    #[serde(default)]
    pub ends_on: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub paper_count: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ExamPaperDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub exam_id: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub max_marks: f64,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub pass_marks: f64,
    #[serde(default)]
    pub exam_on: String,
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub syllabus: serde_json::Value,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ExamMarkDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub exam_paper_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(deserialize_with = "de_opt_money_f64", default)]
    pub marks_obtained: Option<f64>,
    #[serde(default)]
    pub grade: Option<String>,
    #[serde(default)]
    pub is_absent: bool,
    #[serde(default)]
    pub remarks: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ReportCardDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub exam_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub total_obtained: f64,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub total_max: f64,
    #[serde(deserialize_with = "de_money_f64", default)]
    pub percentage: f64,
    #[serde(default)]
    pub rank: Option<i32>,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub published: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_exams(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<ExamDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/exams?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn get_exam(cx: &ApiContext, id: &str) -> Result<ExamDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/exams/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateExamBody<'a> {
    pub name: &'a str,
    pub starts_on: &'a str,
    pub ends_on: &'a str,
}

pub async fn create_exam(cx: &ApiContext, body: &CreateExamBody<'_>) -> Result<ExamDto, ApiError> {
    fetch_json(cx, "POST", "/v1/exams", Some(body)).await
}

pub async fn delete_exam(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/exams/{id}"), None::<&()>).await
}

pub async fn publish_exam(cx: &ApiContext, id: &str) -> Result<ExamDto, ApiError> {
    fetch_json(cx, "POST", &format!("/v1/exams/{id}/publish"), None::<&()>).await
}

pub async fn list_papers(cx: &ApiContext, exam_id: &str) -> Result<Vec<ExamPaperDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/exams/{exam_id}/papers"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreatePaperBody<'a> {
    pub subject: &'a str,
    pub max_marks: f64,
    pub pass_marks: f64,
    pub exam_on: &'a str,
}

pub async fn create_paper(
    cx: &ApiContext,
    exam_id: &str,
    body: &CreatePaperBody<'_>,
) -> Result<ExamPaperDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/exams/{exam_id}/papers"),
        Some(body),
    )
    .await
}

pub async fn list_marks(cx: &ApiContext, paper_id: &str) -> Result<Vec<ExamMarkDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/exam-papers/{paper_id}/marks"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct MarkEntryBody<'a> {
    pub student_profile_id: &'a str,
    pub marks_obtained: Option<f64>,
    pub is_absent: bool,
}

pub async fn bulk_upsert_marks(
    cx: &ApiContext,
    paper_id: &str,
    marks: &[MarkEntryBody<'_>],
) -> Result<serde_json::Value, ApiError> {
    // Backend expects a bare JSON array; surface its validation text directly.
    fetch_json(
        cx,
        "PUT",
        &format!("/v1/exam-papers/{paper_id}/marks"),
        Some(&marks),
    )
    .await
}

pub async fn list_report_cards(
    cx: &ApiContext,
    exam_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ReportCardDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(e) = exam_id.filter(|e| !e.is_empty()) {
        qstr.push_str(&format!("&exam_id={}", q(e)));
    }
    fetch_json(cx, "GET", &format!("/v1/report-cards?{qstr}"), None::<&()>).await
}

pub async fn generate_report_cards(
    cx: &ApiContext,
    exam_id: &str,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/exams/{exam_id}/report-cards/generate"),
        None::<&()>,
    )
    .await
}

pub async fn publish_report_cards(
    cx: &ApiContext,
    exam_id: &str,
) -> Result<serde_json::Value, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/exams/{exam_id}/report-cards/publish"),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// "72.5%" from a 0–100 percentage; non-finite → "—".
pub fn pct_label(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.1}%")
    } else {
        "—".to_string()
    }
}

/// Pass/fail chip from obtained vs pass marks; absent always fails closed.
pub fn mark_result(m: &ExamMarkDto, pass_marks: f64) -> String {
    if m.is_absent {
        return "Absent".to_string();
    }
    match m.marks_obtained {
        Some(obt) if obt >= pass_marks => "Pass".to_string(),
        Some(_) => "Fail".to_string(),
        None => "Ungraded".to_string(),
    }
}

/// Result label when the paper's pass marks may be unknown: em-dash fallback.
pub fn mark_result_opt(m: &ExamMarkDto, pass_marks: Option<f64>) -> String {
    match pass_marks {
        Some(pm) => mark_result(m, pm),
        None => "—".to_string(),
    }
}

pub fn exam_table_rows(items: &[ExamDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|e| {
            DataTableRow::new(
                e.id.clone(),
                vec![
                    e.name.clone(),
                    format!("{} → {}", e.starts_on, e.ends_on),
                    format!("{} papers", e.paper_count),
                    e.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn report_card_rows(items: &[ReportCardDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|r| {
            DataTableRow::new(
                r.id.clone(),
                vec![
                    format!("{}/{}", r.total_obtained, r.total_max),
                    pct_label(r.percentage),
                    r.rank
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    r.result.clone(),
                    if r.published {
                        "Published".to_string()
                    } else {
                        "Draft".to_string()
                    },
                ],
            )
        })
        .collect()
}

/// Client-side YYYY-MM-DD check for inline validation.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

/// Client-side RFC3339 check for paper scheduling.
pub fn is_valid_rfc3339(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s.trim()).is_ok()
}

/// Parse the bulk-marks textarea: `(entries, skipped)`.
///
/// Valid line: `student_profile_id,marks` where marks parses to f64. An
/// *empty* marks field means the student was absent (`None`); a non-empty
/// value that does not parse is a typo, so the line is dropped and counted as
/// `skipped` rather than silently recorded as an absence. Lines without a
/// comma or with an empty id are skipped too. Blank lines are ignored.
pub fn parse_marks_lines(raw: &str) -> (Vec<(String, Option<f64>)>, usize) {
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Some((id_part, rest)) = t.split_once(',') else {
            skipped += 1;
            continue;
        };
        let id = id_part.trim().to_string();
        if id.is_empty() {
            skipped += 1;
            continue;
        }
        let value = rest.trim();
        let m = if value.is_empty() {
            None
        } else {
            match value.parse::<f64>() {
                Ok(v) => Some(v),
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            }
        };
        entries.push((id, m));
    }
    (entries, skipped)
}

/// Pure marks rows (hoisted out of rsx so the panel can memoize the call).
pub fn mark_table_rows(items: &[ExamMarkDto], pass: Option<f64>) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|m| {
            DataTableRow::new(
                m.id.clone(),
                vec![
                    m.student_profile_id.clone(),
                    m.marks_obtained
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    mark_result_opt(m, pass),
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Exams hub: exam list + detail + publish, papers per exam, marks entry,
/// and report cards with generate/publish.
#[component]
pub fn ExamsPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let mut exam_name = use_signal(String::new);
    let mut exam_start = use_signal(String::new);
    let mut exam_end = use_signal(String::new);
    let mut selected_exam = use_signal(|| None::<String>);
    let mut paper_subject = use_signal(String::new);
    let mut paper_max = use_signal(|| "100".to_string());
    let mut paper_pass = use_signal(|| "40".to_string());
    let mut paper_on = use_signal(String::new);
    let mut selected_paper = use_signal(|| None::<String>);
    let mut marks_text = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let exams = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_exams(&cx, limit + 1, o).await }
        }
    });
    let exams_handle = exams;
    let papers = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected_exam();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(list_papers(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });
    let papers_handle = papers;
    let marks = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected_paper();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(list_marks(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });
    let marks_handle = marks;
    let cards = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let exam = selected_exam();
            let exam = exam.clone();
            async move { list_report_cards(&cx, exam.as_deref(), 100, 0).await }
        }
    });
    let cards_handle = cards;
    // Perf: memoize the marks row build (pure helper stays outside rsx).
    let marks_rows_memo = use_memo({
        let marks = marks;
        let papers = papers;
        let selected_paper = selected_paper;
        move || {
            let pass: Option<f64> = papers
                .read()
                .as_ref()
                .and_then(|o| o.as_ref())
                .and_then(|r| r.as_ref().ok())
                .and_then(|list| {
                    let want = selected_paper();
                    list.iter()
                        .find(|p| Some(p.id.clone()) == want)
                        .map(|p| p.pass_marks)
                });
            match &*marks.read() {
                Some(Some(Ok(items))) => mark_table_rows(items, pass),
                _ => vec![],
            }
        }
    });

    let exams_body: Element = match &*exams.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load exams: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No exams yet".to_string(),
                description: "Create a term exam (Mid-Term, Finals) to schedule papers.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<ExamDto> = items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Exam"),
                        DataTableColumn::new("range", "Range"),
                        DataTableColumn::new("papers", "Papers"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows: exam_table_rows(&page_items),
                    caption: "Exams".to_string(),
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
                    label { r#for: "exam-detail", "Papers & report cards for" }
                    select {
                        id: "exam-detail",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected_paper.set(None);
                            selected_exam.set(if v.is_empty() { None } else { Some(v) });
                        },
                        option { value: "", "Pick an exam…" }
                        for e in &page_items {
                            option { key: "{e.id}", value: "{e.id}", "{e.name} ({e.status})" }
                        }
                    }
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for e in &page_items {
                            span { key: "{e.id}",
                                if e.status == "draft" {
                                    Button {
                                        label: format!("Publish {}", e.name),
                                        variant: ButtonVariant::Secondary,
                                        size: ButtonSize::Sm,
                                        on_click: {
                                            let cx = cx.clone();
                                            let id = e.id.clone();
                                        let exams_handle = exams_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut exams_handle = exams_handle;
                                            spawn(async move {
                                                match publish_exam(&cx, &id).await {
                                                    Ok(_) => exams_handle.restart(),
                                                    Err(err) => msg.set(Some(format!("Publish failed: {err}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                            Button {
                                label: if confirm_armed() == Some(e.id.clone()) { "Click again to confirm".to_string() } else { format!("Delete {}", e.name) },
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = e.id.clone();
                                    let exams_handle = exams_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        if confirm_armed() != Some(id.clone()) {
                                            confirm_armed.set(Some(id.clone()));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut exams_handle = exams_handle;
                                        spawn(async move {
                                            match delete_exam(&cx, &id).await {
                                                Ok(_) => exams_handle.restart(),
                                                Err(err) => msg.set(Some(format!("Delete failed: {err}"))),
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

    let papers_body: Element = match &*papers.read() {
        None => rsx! {},
        Some(None) => rsx! {},
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load papers: {e}" } },
        Some(Some(Ok(items))) if items.is_empty() => {
            rsx! { p { class: "muted", "No papers yet for this exam." } }
        }
        Some(Some(Ok(items))) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("subject", "Subject"),
                    DataTableColumn::new("marks", "Max / pass"),
                    DataTableColumn::new("on", "Exam on"),
                ],
                rows: items
                    .iter()
                    .map(|p| DataTableRow::new(p.id.clone(), vec![p.subject.clone(), format!("{}/{}", p.max_marks, p.pass_marks), p.exam_on.clone()]))
                    .collect(),
                caption: "Papers".to_string(),
            }
            div { class: "erp-detail-picker",
                label { r#for: "paper-detail", "Marks for paper" }
                select {
                    id: "paper-detail",
                    onchange: move |evt| {
                        let v = evt.value();
                        selected_paper.set(if v.is_empty() { None } else { Some(v) });
                    },
                    option { value: "", "Pick a paper…" }
                    for p in items {
                        option { key: "{p.id}", value: "{p.id}", "{p.subject}" }
                    }
                }
            }
        },
    };

    // Thread the selected paper's pass marks into the marks table; em-dash
    // when the paper is unknown (e.g. still loading).
    let selected_pass: Option<f64> = papers
        .read()
        .as_ref()
        .and_then(|o| o.as_ref())
        .and_then(|r| r.as_ref().ok())
        .and_then(|list| {
            let want = selected_paper();
            list.iter()
                .find(|p| Some(p.id.clone()) == want)
                .map(|p| p.pass_marks)
        });
    let marks_body: Element = match &*marks.read() {
        None => rsx! {},
        Some(None) => rsx! {},
        Some(Some(Err(e))) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load marks: {e}" }
        },
        Some(Some(Ok(items))) if items.is_empty() => {
            rsx! {
                EmptyState {
                    title: "No marks yet".to_string(),
                    description: "No marks entered for this paper yet.".to_string(),
                }
            }
        }
        Some(Some(Ok(items))) => {
            let rows = marks_rows_memo();
            let _ = (items, selected_pass);
            rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("student", "Student"),
                    DataTableColumn::new("marks", "Marks"),
                    DataTableColumn::new("result", "Result"),
                ],
                rows,
                caption: "Marks".to_string(),
            }
            }
        }
    };

    let cards_body: Element = match &*cards.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load report cards: {e}" } },
        Some(Ok(items)) if items.is_empty() => {
            rsx! { p { class: "muted", "No report cards yet — generate them once marks are in." } }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("total", "Total"),
                    DataTableColumn::new("pct", "%"),
                    DataTableColumn::new("rank", "Rank"),
                    DataTableColumn::new("result", "Result"),
                    DataTableColumn::new("pub", "Published"),
                ],
                rows: report_card_rows(items),
                caption: "Report cards".to_string(),
            }
            p { class: "muted", "Showing first 100 report cards for this exam." }
        },
    };

    rsx! {
        section { class: "erp-panel erp-exams",
            h2 { class: "erp-panel-title", "Exams & report cards" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        Input {
                            value: exam_name(),
                            placeholder: "Exam name (e.g. Mid-Term)".to_string(),
                            on_input: move |v| exam_name.set(v),
                        }
                        div { class: "erp-form-row",
                            Input {
                                value: exam_start(),
                                placeholder: "Starts (YYYY-MM-DD)".to_string(),
                                on_input: move |v| exam_start.set(v),
                            }
                            Input {
                                value: exam_end(),
                                placeholder: "Ends (YYYY-MM-DD)".to_string(),
                                on_input: move |v| exam_end.set(v),
                            }
                        }
                        if !exam_start().trim().is_empty() && !is_valid_ymd(&exam_start()) {
                            p { class: "error", "Starts date must be YYYY-MM-DD." }
                        }
                        if !exam_end().trim().is_empty() && !is_valid_ymd(&exam_end()) {
                            p { class: "error", "Ends date must be YYYY-MM-DD." }
                        }
                        Button {
                            label: "Add exam".to_string(),
                            disabled: exam_name().trim().is_empty() || exam_start().trim().is_empty() || exam_end().trim().is_empty() || !is_valid_ymd(&exam_start()) || !is_valid_ymd(&exam_end()),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut exams_handle = exams_handle;
                                    let (n, s, e) = (exam_name().trim().to_string(), exam_start().trim().to_string(), exam_end().trim().to_string());
                                    if !is_valid_ymd(&s) || !is_valid_ymd(&e) {
                                        msg.set(Some("Dates must be YYYY-MM-DD.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let body = CreateExamBody { name: &n, starts_on: &s, ends_on: &e };
                                        match create_exam(&cx, &body).await {
                                            Ok(_) => {
                                                exam_name.set(String::new());
                                                exam_start.set(String::new());
                                                exam_end.set(String::new());
                                                exams_handle.restart();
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
            {exams_body}
            if selected_exam().is_some() {
                h3 { class: "erp-subhead", "Papers" }
                if can_write {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: paper_subject(),
                            placeholder: "Subject".to_string(),
                            on_input: move |v| paper_subject.set(v),
                        }
                        Input {
                            value: paper_max(),
                            placeholder: "Max marks (default 100)".to_string(),
                            on_input: move |v| paper_max.set(v),
                        }
                        if !paper_max().trim().is_empty() && paper_max().trim().parse::<f64>().is_err() {
                            p { class: "error", "Max marks must be a number." }
                        }
                        Input {
                            value: paper_pass(),
                            placeholder: "Pass marks (default 40)".to_string(),
                            on_input: move |v| paper_pass.set(v),
                        }
                        if !paper_pass().trim().is_empty() && paper_pass().trim().parse::<f64>().is_err() {
                            p { class: "error", "Pass marks must be a number." }
                        }
                        Input {
                            value: paper_on(),
                            placeholder: "Exam on (RFC3339)".to_string(),
                            on_input: move |v| paper_on.set(v),
                        }
                        if !paper_on().trim().is_empty() && !is_valid_rfc3339(&paper_on()) {
                            p { class: "error", "Exam-on must be RFC3339 (e.g. 2026-09-01T10:00:00Z)." }
                        }
                        Button {
                            label: "Add paper".to_string(),
                            disabled: paper_subject().trim().is_empty() || paper_on().trim().is_empty() || !is_valid_rfc3339(&paper_on()) || (!paper_max().trim().is_empty() && paper_max().trim().parse::<f64>().is_err()) || (!paper_pass().trim().is_empty() && paper_pass().trim().parse::<f64>().is_err()),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut papers_handle = papers_handle;
                                    let (exam, subj, on, max_raw, pass_raw) = (selected_exam().unwrap_or_default(), paper_subject().trim().to_string(), paper_on().trim().to_string(), paper_max().trim().to_string(), paper_pass().trim().to_string());
                                    if !is_valid_rfc3339(&on) {
                                        msg.set(Some("Exam-on must be RFC3339.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let max: f64 = if max_raw.is_empty() {
                                            100.0
                                        } else {
                                            match max_raw.parse() {
                                                Ok(v) => v,
                                                Err(_) => {
                                                    msg.set(Some("Max marks must be a number.".to_string()));
                                                    return;
                                                }
                                            }
                                        };
                                        let pass: f64 = if pass_raw.is_empty() {
                                            40.0
                                        } else {
                                            match pass_raw.parse() {
                                                Ok(v) => v,
                                                Err(_) => {
                                                    msg.set(Some("Pass marks must be a number.".to_string()));
                                                    return;
                                                }
                                            }
                                        };
                                        let body = CreatePaperBody { subject: &subj, max_marks: max, pass_marks: pass, exam_on: &on };
                                        match create_paper(&cx, &exam, &body).await {
                                            Ok(_) => {
                                                paper_subject.set(String::new());
                                                papers_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Paper failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                {papers_body}
                if can_write {
                    div { class: "erp-inline-actions",
                        Button {
                            label: "Generate report cards".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: selected_exam().is_none(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut cards_handle = cards_handle;
                                    let exam = selected_exam().unwrap_or_default();
                                    spawn(async move {
                                        match generate_report_cards(&cx, &exam).await {
                                            Ok(_) => cards_handle.restart(),
                                            Err(e) => msg.set(Some(format!("Generate failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                        Button {
                            label: "Publish all report cards".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: selected_exam().is_none(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut cards_handle = cards_handle;
                                    let exam = selected_exam().unwrap_or_default();
                                    spawn(async move {
                                        match publish_report_cards(&cx, &exam).await {
                                            Ok(_) => cards_handle.restart(),
                                            Err(e) => msg.set(Some(format!("Publish failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                if selected_paper().is_some() {
                    h3 { class: "erp-subhead", "Marks" }
                    {marks_body}
                    if can_write {
                        div { class: "erp-form",
                            // A single-line <input> silently drops newlines, so
                            // "one per line" needs a real textarea here.
                            textarea {
                                class: "ds-input erp-json-input",
                                rows: "8",
                                placeholder: "One per line: student_profile_id,marks  (e.g. uuid,78). Leave the marks blank to record an absence.",
                                value: "{marks_text()}",
                                oninput: move |evt| marks_text.set(evt.value()),
                            }
                            {
                                let (preview_entries, preview_skipped) = parse_marks_lines(&marks_text());
                                rsx! {
                                    p { class: "muted", "{preview_entries.len()} valid entries" }
                                    if preview_skipped > 0 {
                                        p { class: "error", "{preview_skipped} lines skipped (expected id,marks)." }
                                    }
                                }
                            }
                            Button {
                                label: "Save marks".to_string(),
                                disabled: marks_text().trim().is_empty(),
                                on_click: {
                                    let cx = cx.clone();
                                    move |_| {
                                        let cx = cx.clone();
                                        let mut marks_handle = marks_handle;
                                        let (paper, raw) = (selected_paper().unwrap_or_default(), marks_text().trim().to_string());
                                        spawn(async move {
                                            let (owned, skipped) = parse_marks_lines(&raw);
                                            if skipped > 0 {
                                                msg.set(Some(format!("{skipped} lines skipped (expected id,marks).")));
                                            }
                                            let bodies: Vec<MarkEntryBody<'_>> = owned
                                                .iter()
                                                .map(|(id, m)| MarkEntryBody {
                                                    student_profile_id: id.as_str(),
                                                    marks_obtained: *m,
                                                    is_absent: m.is_none(),
                                                })
                                                .collect();
                                            match bulk_upsert_marks(&cx, &paper, &bodies).await {
                                                Ok(_) => {
                                                    marks_text.set(String::new());
                                                    marks_handle.restart();
                                                }
                                                Err(e) => msg.set(Some(format!("Marks save failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
                h3 { class: "erp-subhead", "Report cards" }
                {cards_body}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(obt: Option<f64>, absent: bool) -> ExamMarkDto {
        ExamMarkDto {
            id: "m".to_string(),
            exam_paper_id: "p".to_string(),
            student_profile_id: "s".to_string(),
            marks_obtained: obt,
            grade: None,
            is_absent: absent,
            remarks: None,
            updated_at: String::new(),
        }
    }

    #[test]
    fn pct_label_formats_and_guards() {
        assert_eq!(pct_label(72.5), "72.5%");
        assert_eq!(pct_label(f64::NAN), "—");
    }

    #[test]
    fn mark_result_grades_against_pass_marks() {
        assert_eq!(mark_result(&mark(Some(80.0), false), 40.0), "Pass");
        assert_eq!(mark_result(&mark(Some(10.0), false), 40.0), "Fail");
        assert_eq!(mark_result(&mark(None, true), 40.0), "Absent");
        assert_eq!(mark_result(&mark(None, false), 40.0), "Ungraded");
    }

    #[test]
    fn parse_marks_lines_separates_absent_from_typo() {
        let (entries, skipped) = parse_marks_lines("a,78\nb,\nc,7O\n,9\nd\n\n");
        assert_eq!(
            entries,
            vec![("a".to_string(), Some(78.0)), ("b".to_string(), None)]
        );
        // "c,7O" (letter O), ",9" (no id) and "d" (no comma).
        assert_eq!(skipped, 3);
    }

    #[test]
    fn report_card_rows_render_totals_and_state() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("total", "Total")],
                    rows,
                    caption: "Cards".to_string(),
                }
            }
        }
        let cards = vec![ReportCardDto {
            id: "c1".to_string(),
            exam_id: "e".to_string(),
            student_profile_id: "s".to_string(),
            total_obtained: 380.0,
            total_max: 500.0,
            percentage: 76.0,
            rank: Some(3),
            result: "pass".to_string(),
            published: false,
            published_at: None,
            updated_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, report_card_rows(&cards));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("380/500"), "got: {html}");
        assert!(html.contains("76.0%"), "got: {html}");
        assert!(html.contains("Draft"), "got: {html}");
    }

    #[test]
    fn exam_dto_forward_compat() {
        let e: ExamDto = serde_json::from_str(r#"{"name":"Finals"}"#).unwrap();
        assert_eq!(e.name, "Finals");
        assert_eq!(e.paper_count, 0);
    }
}
