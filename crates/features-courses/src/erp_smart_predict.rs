// crates/features-courses/src/erp_smart_predict.rs
//! AulaLite ERP — smart prediction suite (Phase E): admission-funnel enrolment
//! scores, student dropout risk, fee promise-to-pay segments, grievance
//! triage routing, and the OCR intake pipeline with human review and
//! duplicate fingerprints.
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_predict.rs`. Model
//! probabilities (`p_enrol`, `risk`, `ptp`) cross the wire as `NUMERIC` —
//! serialized as a JSON string *or* number — so they use the lenient
//! `de_num_str` deserializer into a display-ready `String`.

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

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

/// Lenient numeric deserializer: accepts `"0.62"`, `0.62`, or `0` — NUMERIC
/// columns may arrive as either shape.
fn de_num_str<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl Visitor<'_> for V {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a number as string or number")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
            Ok(v.to_string())
        }
    }
    d.deserialize_any(V)
}

fn default_zero_num() -> String {
    "0".to_string()
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct EnrolScoreDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub lead_id: String,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub p_enrol: String,
    #[serde(default)]
    pub band: String,
    #[serde(default)]
    pub drivers: serde_json::Value,
    #[serde(default)]
    pub computed_at: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct EnrolRecomputeDto {
    #[serde(default)]
    pub recomputed: i64,
    #[serde(default)]
    pub top_risks: Vec<EnrolScoreDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DropoutScoreDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub risk: String,
    #[serde(default)]
    pub drivers: serde_json::Value,
    #[serde(default)]
    pub computed_at: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DropoutRecomputeDto {
    #[serde(default)]
    pub recomputed: i64,
    #[serde(default)]
    pub top_risks: Vec<DropoutScoreDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FeePtpDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub ptp: String,
    #[serde(default)]
    pub segment: String,
    #[serde(default)]
    pub drivers: serde_json::Value,
    #[serde(default)]
    pub computed_at: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PtpRecomputeDto {
    #[serde(default)]
    pub recomputed: i64,
    #[serde(default)]
    pub top_risks: Vec<FeePtpDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TriageQueueDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub grievance_id: Option<String>,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub urgency: String,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub sla_due: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub source_text: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TriageClassifyDto {
    #[serde(default)]
    pub grievance_id: Option<String>,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub urgency: String,
    #[serde(default)]
    pub hits: serde_json::Value,
    #[serde(default)]
    pub queue: Option<TriageQueueDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct OcrJobDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub vault_doc_id: Option<String>,
    #[serde(default)]
    pub file_key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub extracted: serde_json::Value,
    #[serde(default)]
    pub mismatches: serde_json::Value,
    #[serde(default)]
    pub requested_by: String,
    #[serde(default)]
    pub reviewed_by: Option<String>,
    #[serde(default)]
    pub reviewed_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct OcrDuplicateGroupDto {
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub occurrences: i64,
    #[serde(default)]
    pub student_profile_id: Option<String>,
    #[serde(default)]
    pub last_seen: String,
    #[serde(default)]
    pub sample_job_id: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

pub async fn enrol_recompute(cx: &ApiContext) -> Result<EnrolRecomputeDto, ApiError> {
    fetch_json(cx, "POST", "/v1/predict/enrol/recompute", None::<&()>).await
}

pub async fn list_enrol_scores(
    cx: &ApiContext,
    band: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<EnrolScoreDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(b) = band.filter(|b| !b.is_empty()) {
        qstr.push_str(&format!("&band={}", q(b)));
    }
    fetch_json(cx, "GET", &format!("/v1/predict/enrol?{qstr}"), None::<&()>).await
}

pub async fn dropout_recompute(cx: &ApiContext) -> Result<DropoutRecomputeDto, ApiError> {
    fetch_json(cx, "POST", "/v1/predict/dropout/recompute", None::<&()>).await
}

pub async fn list_dropout_scores(
    cx: &ApiContext,
    min_risk: Option<f64>,
    limit: i64,
    offset: i64,
) -> Result<Vec<DropoutScoreDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(v) = min_risk {
        qstr.push_str(&format!("&min_risk={v:.3}"));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/predict/dropout?{qstr}"),
        None::<&()>,
    )
    .await
}

pub async fn ptp_recompute(cx: &ApiContext) -> Result<PtpRecomputeDto, ApiError> {
    fetch_json(cx, "POST", "/v1/predict/ptp/recompute", None::<&()>).await
}

pub async fn list_ptp_segments(
    cx: &ApiContext,
    segment: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<FeePtpDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = segment.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&segment={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/predict/ptp?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct TriageClassifyBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grievance_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<&'a str>,
}

pub async fn triage_classify(
    cx: &ApiContext,
    body: &TriageClassifyBody<'_>,
) -> Result<TriageClassifyDto, ApiError> {
    fetch_json(cx, "POST", "/v1/triage/classify", Some(body)).await
}

pub async fn list_triage_queue(
    cx: &ApiContext,
    status: Option<&str>,
    urgency: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<TriageQueueDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    if let Some(u) = urgency.filter(|u| !u.is_empty()) {
        qstr.push_str(&format!("&urgency={}", q(u)));
    }
    fetch_json(cx, "GET", &format!("/v1/triage/queue?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct TriageAssignBody<'a> {
    pub assignee: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'a str>,
}

pub async fn triage_assign(
    cx: &ApiContext,
    id: &str,
    assignee: &str,
) -> Result<TriageQueueDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/triage/{id}/assign"),
        Some(&TriageAssignBody {
            assignee,
            status: None,
        }),
    )
    .await
}

pub async fn list_ocr_jobs(
    cx: &ApiContext,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<OcrJobDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    fetch_json(cx, "GET", &format!("/v1/ocr/jobs?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct OcrCreateBody<'a> {
    pub file_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_doc_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<serde_json::Value>,
}

pub async fn create_ocr_job(
    cx: &ApiContext,
    body: &OcrCreateBody<'_>,
) -> Result<OcrJobDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ocr/jobs", Some(body)).await
}

pub async fn review_ocr_job(
    cx: &ApiContext,
    id: &str,
    action: &str,
) -> Result<OcrJobDto, ApiError> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        action: &'a str,
    }
    fetch_json(
        cx,
        "POST",
        &format!("/v1/ocr/jobs/{id}/review"),
        Some(&Body { action }),
    )
    .await
}

pub async fn list_ocr_duplicates(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<OcrDuplicateGroupDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/ocr/duplicates?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Band thresholds mirroring the backend stub: high >= .75, med >= .5,
/// low >= .25, else rare.
pub fn band_for_probability(p: f64) -> &'static str {
    if p >= 0.75 {
        "high"
    } else if p >= 0.5 {
        "med"
    } else if p >= 0.25 {
        "low"
    } else {
        "rare"
    }
}

/// Display a 0..1 NUMERIC string as a percentage; garbage renders as "—".
pub fn pct_label(num: &str) -> String {
    match num.trim().parse::<f64>() {
        Ok(v) if (0.0..=1.0).contains(&v) => format!("{:.1}%", v * 100.0),
        _ => "—".to_string(),
    }
}

/// True when the min-risk filter box is empty or parses into 0..=1.
pub fn valid_min_risk(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    match t.parse::<f64>() {
        Ok(v) => (0.0..=1.0).contains(&v),
        Err(_) => false,
    }
}

/// Short label for action buttons (first 8 chars of a UUID).
pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// One-line summary of an OCR extraction JSON: type · name · dob · confidence.
pub fn ocr_summary(extracted: &serde_json::Value) -> String {
    let get = |k: &str| {
        extracted
            .get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("—")
            .to_string()
    };
    format!(
        "{} · {} · {} · conf {}",
        get("doc_type"),
        get("full_name"),
        get("dob"),
        get("confidence")
    )
}

/// Count of mismatch records in an OCR job (mismatch array length).
pub fn ocr_mismatch_count(job: &OcrJobDto) -> usize {
    job.mismatches
        .as_array()
        .map(std::vec::Vec::len)
        .unwrap_or(0)
}

pub fn enrol_table_rows(items: &[EnrolScoreDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|e| {
            DataTableRow::new(
                e.id.clone(),
                vec![
                    short_id(&e.lead_id),
                    pct_label(&e.p_enrol),
                    e.band.clone(),
                    e.computed_at.clone(),
                ],
            )
        })
        .collect()
}

pub fn dropout_table_rows(items: &[DropoutScoreDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|d| {
            DataTableRow::new(
                d.id.clone(),
                vec![
                    short_id(&d.student_profile_id),
                    pct_label(&d.risk),
                    d.computed_at.clone(),
                ],
            )
        })
        .collect()
}

pub fn ptp_table_rows(items: &[FeePtpDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|f| {
            DataTableRow::new(
                f.id.clone(),
                vec![
                    short_id(&f.student_profile_id),
                    pct_label(&f.ptp),
                    f.segment.clone(),
                    f.computed_at.clone(),
                ],
            )
        })
        .collect()
}

pub fn triage_table_rows(items: &[TriageQueueDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|t| {
            DataTableRow::new(
                t.id.clone(),
                vec![
                    t.category.clone(),
                    t.urgency.clone(),
                    t.assignee
                        .as_deref()
                        .map(short_id)
                        .unwrap_or_else(|| "—".to_string()),
                    t.sla_due.clone().unwrap_or_else(|| "—".to_string()),
                    t.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn ocr_table_rows(items: &[OcrJobDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|j| {
            DataTableRow::new(
                j.id.clone(),
                vec![
                    short_id(&j.file_key),
                    ocr_summary(&j.extracted),
                    ocr_mismatch_count(j).to_string(),
                    j.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn duplicates_table_rows(items: &[OcrDuplicateGroupDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|d| {
            DataTableRow::new(
                d.sample_job_id.clone(),
                vec![
                    d.fingerprint.clone(),
                    d.occurrences.to_string(),
                    d.last_seen.clone(),
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Which slice of the prediction suite a page shows. `All` renders every
/// board (the Smart AI overview); the focused variants keep deep-link pages
/// light and avoid firing requests for hidden boards.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SmartPredictSection {
    #[default]
    All,
    Enrol,
    Dropout,
    Ptp,
    Triage,
    Ocr,
}

/// Smart prediction suite: enrol board, dropout board, PTP segments, triage
/// queue, and the OCR intake pipeline. `can_write` gates recomputes,
/// classify, assign, job create, and review actions.
#[component]
pub fn PredictSmartPanel(can_write: bool, section: SmartPredictSection) -> Element {
    let cx = use_api();
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let confirm_armed = use_signal(|| None::<String>);

    let want_enrol = matches!(
        section,
        SmartPredictSection::All | SmartPredictSection::Enrol
    );
    let want_dropout = matches!(
        section,
        SmartPredictSection::All | SmartPredictSection::Dropout
    );
    let want_ptp = matches!(section, SmartPredictSection::All | SmartPredictSection::Ptp);
    let want_triage = matches!(
        section,
        SmartPredictSection::All | SmartPredictSection::Triage
    );
    let want_ocr = matches!(section, SmartPredictSection::All | SmartPredictSection::Ocr);

    // --- Enrol board -------------------------------------------------------
    let mut enrol_offset = use_signal(|| 0i64);
    let mut enrol_band = use_signal(String::new);
    let enrol = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, b) = (enrol_offset(), enrol_band());
            let b = b.clone();
            let want = want_enrol;
            async move {
                if !want {
                    return None;
                }
                let band = if b.is_empty() { None } else { Some(b.as_str()) };
                // Fetch one extra row to fix the has_more off-by-one.
                Some(list_enrol_scores(&cx, band, limit + 1, o).await)
            }
        }
    });
    let enrol_handle = enrol;

    let enrol_band_filter = enrol_band();
    let enrol_body: Element = if !want_enrol {
        rsx! {}
    } else {
        match &*enrol.read() {
            Some(None) | None => rsx! {
                div { class: "erp-loading",
                    SkeletonLine { width: "70%".to_string() }
                    SkeletonLine { width: "55%".to_string() }
                }
            },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load enrol scores: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() && enrol_offset() == 0 => rsx! {
                EmptyState {
                    title: "No enrol scores".to_string(),
                    description: "Run a recompute to score the open admission leads.".to_string(),
                }
            },
            Some(Some(Ok(items))) => {
                let has_more = items.len() as i64 > limit;
                let page_items: Vec<EnrolScoreDto> =
                    items.iter().take(limit as usize).cloned().collect();
                rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("lead", "Lead"),
                            DataTableColumn::new("p", "P(enrol)"),
                            DataTableColumn::new("band", "Band"),
                            DataTableColumn::new("at", "Computed"),
                        ],
                        rows: enrol_table_rows(&page_items),
                        caption: "Enrolment scores".to_string(),
                    }
                    div { class: "erp-pager",
                        Button {
                            label: "← Prev".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: enrol_offset() == 0,
                            on_click: move |_| enrol_offset.set((enrol_offset() - limit).max(0)),
                        }
                        span { class: "muted", "Offset {enrol_offset()}" }
                        Button {
                            label: "Next →".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: !has_more,
                            on_click: move |_| enrol_offset.set(enrol_offset() + limit),
                        }
                    }
                }
            }
        }
    };

    // --- Dropout board -----------------------------------------------------
    let mut dropout_offset = use_signal(|| 0i64);
    let mut dropout_min = use_signal(String::new);
    let mut dropout_min_applied = use_signal(String::new);
    let dropout = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, applied) = (dropout_offset(), dropout_min_applied());
            let applied = applied.clone();
            let want = want_dropout;
            async move {
                if !want {
                    return None;
                }
                let min = applied.trim().parse::<f64>().ok();
                Some(list_dropout_scores(&cx, min, limit + 1, o).await)
            }
        }
    });
    let dropout_handle = dropout;

    let dropout_min_invalid = !valid_min_risk(&dropout_min());
    let dropout_body: Element = if !want_dropout {
        rsx! {}
    } else {
        match &*dropout.read() {
            Some(None) | None => rsx! {
                div { class: "erp-loading",
                    SkeletonLine { width: "70%".to_string() }
                    SkeletonLine { width: "55%".to_string() }
                }
            },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load dropout scores: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() && dropout_offset() == 0 => rsx! {
                EmptyState {
                    title: "No dropout scores".to_string(),
                    description: "Run a recompute to score active students.".to_string(),
                }
            },
            Some(Some(Ok(items))) => {
                let has_more = items.len() as i64 > limit;
                let page_items: Vec<DropoutScoreDto> =
                    items.iter().take(limit as usize).cloned().collect();
                rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("student", "Student"),
                            DataTableColumn::new("risk", "Risk"),
                            DataTableColumn::new("at", "Computed"),
                        ],
                        rows: dropout_table_rows(&page_items),
                        caption: "Dropout risk".to_string(),
                    }
                    div { class: "erp-pager",
                        Button {
                            label: "← Prev".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: dropout_offset() == 0,
                            on_click: move |_| dropout_offset.set((dropout_offset() - limit).max(0)),
                        }
                        span { class: "muted", "Offset {dropout_offset()}" }
                        Button {
                            label: "Next →".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: !has_more,
                            on_click: move |_| dropout_offset.set(dropout_offset() + limit),
                        }
                    }
                }
            }
        }
    };

    // --- PTP segments ------------------------------------------------------
    let mut ptp_offset = use_signal(|| 0i64);
    let mut ptp_segment = use_signal(String::new);
    let ptp = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, seg) = (ptp_offset(), ptp_segment());
            let seg = seg.clone();
            let want = want_ptp;
            async move {
                if !want {
                    return None;
                }
                let segment = if seg.is_empty() {
                    None
                } else {
                    Some(seg.as_str())
                };
                Some(list_ptp_segments(&cx, segment, limit + 1, o).await)
            }
        }
    });
    let ptp_handle = ptp;

    let ptp_segment_filter = ptp_segment();
    let ptp_body: Element = if !want_ptp {
        rsx! {}
    } else {
        match &*ptp.read() {
            Some(None) | None => rsx! {
                div { class: "erp-loading",
                    SkeletonLine { width: "70%".to_string() }
                    SkeletonLine { width: "55%".to_string() }
                }
            },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load PTP segments: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() && ptp_offset() == 0 => rsx! {
                EmptyState {
                    title: "No PTP segments".to_string(),
                    description: "Run a recompute to segment payers by promise-to-pay.".to_string(),
                }
            },
            Some(Some(Ok(items))) => {
                let has_more = items.len() as i64 > limit;
                let page_items: Vec<FeePtpDto> =
                    items.iter().take(limit as usize).cloned().collect();
                rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("student", "Student"),
                            DataTableColumn::new("ptp", "P(pay)"),
                            DataTableColumn::new("segment", "Segment"),
                            DataTableColumn::new("at", "Computed"),
                        ],
                        rows: ptp_table_rows(&page_items),
                        caption: "Promise-to-pay segments".to_string(),
                    }
                    div { class: "erp-pager",
                        Button {
                            label: "← Prev".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: ptp_offset() == 0,
                            on_click: move |_| ptp_offset.set((ptp_offset() - limit).max(0)),
                        }
                        span { class: "muted", "Offset {ptp_offset()}" }
                        Button {
                            label: "Next →".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: !has_more,
                            on_click: move |_| ptp_offset.set(ptp_offset() + limit),
                        }
                    }
                }
            }
        }
    };

    // --- Triage queue ------------------------------------------------------
    let mut triage_offset = use_signal(|| 0i64);
    let mut triage_status = use_signal(String::new);
    let mut triage_urgency = use_signal(String::new);
    let mut cls_grievance_id = use_signal(String::new);
    let mut cls_text = use_signal(String::new);
    let mut assignee = use_signal(String::new);
    let mut last_classify = use_signal(|| None::<TriageClassifyDto>);
    let triage = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st, ur) = (triage_offset(), triage_status(), triage_urgency());
            let (st, ur) = (st.clone(), ur.clone());
            let want = want_triage;
            async move {
                if !want {
                    return None;
                }
                let status = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                let urgency = if ur.is_empty() {
                    None
                } else {
                    Some(ur.as_str())
                };
                Some(list_triage_queue(&cx, status, urgency, limit + 1, o).await)
            }
        }
    });
    let triage_handle = triage;

    let triage_status_filter = triage_status();
    let triage_urgency_filter = triage_urgency();
    let classify_enabled = !cls_grievance_id().trim().is_empty() || !cls_text().trim().is_empty();
    let assignee_len = assignee().trim().chars().count();
    let triage_body: Element = if !want_triage {
        rsx! {}
    } else {
        match &*triage.read() {
            Some(None) | None => rsx! {
                div { class: "erp-loading",
                    SkeletonLine { width: "70%".to_string() }
                    SkeletonLine { width: "55%".to_string() }
                }
            },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load triage queue: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() && triage_offset() == 0 => rsx! {
                EmptyState {
                    title: "Triage queue is empty".to_string(),
                    description: "Classify a grievance or free text to enqueue it.".to_string(),
                }
            },
            Some(Some(Ok(items))) => {
                let has_more = items.len() as i64 > limit;
                let page_items: Vec<TriageQueueDto> =
                    items.iter().take(limit as usize).cloned().collect();
                rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("cat", "Category"),
                            DataTableColumn::new("urg", "Urgency"),
                            DataTableColumn::new("assignee", "Assignee"),
                            DataTableColumn::new("sla", "SLA due"),
                            DataTableColumn::new("status", "Status"),
                        ],
                        rows: triage_table_rows(&page_items),
                        caption: "Triage queue".to_string(),
                    }
                    div { class: "erp-pager",
                        Button {
                            label: "← Prev".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: triage_offset() == 0,
                            on_click: move |_| triage_offset.set((triage_offset() - limit).max(0)),
                        }
                        span { class: "muted", "Offset {triage_offset()}" }
                        Button {
                            label: "Next →".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: !has_more,
                            on_click: move |_| triage_offset.set(triage_offset() + limit),
                        }
                    }
                    if can_write {
                        div { class: "erp-inline-actions",
                            for t in &page_items {
                                if t.status != "resolved" {
                                    span { key: "{t.id}",
                                        Button {
                                            label: format!("Assign {}", short_id(&t.id)),
                                            variant: ButtonVariant::Ghost,
                                            size: ButtonSize::Sm,
                                            disabled: assignee_len < 8,
                                            on_click: {
                                                let cx = cx.clone();
                                                let id = t.id.clone();
                                                let triage_handle = triage_handle;
                                                move |_| {
                                                    let cx = cx.clone();
                                                    let id = id.clone();
                                                    let mut triage_handle = triage_handle;
                                                    let who = assignee().trim().to_string();
                                                    spawn(async move {
                                                        match triage_assign(&cx, &id, &who).await {
                                                            Ok(_) => triage_handle.restart(),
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
                }
            }
        }
    };

    // --- OCR jobs ----------------------------------------------------------
    let mut ocr_offset = use_signal(|| 0i64);
    let mut ocr_status = use_signal(String::new);
    let mut ocr_file_key = use_signal(String::new);
    let mut ocr_vault_doc = use_signal(String::new);
    let mut ocr_form_json = use_signal(String::new);
    let ocr = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st) = (ocr_offset(), ocr_status());
            let st = st.clone();
            let want = want_ocr;
            async move {
                if !want {
                    return None;
                }
                let status = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                Some(list_ocr_jobs(&cx, status, limit + 1, o).await)
            }
        }
    });
    let ocr_handle = ocr;
    let duplicates = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let want = want_ocr;
            async move {
                if !want {
                    return None;
                }
                Some(list_ocr_duplicates(&cx, 50, 0).await)
            }
        }
    });
    let duplicates_handle = duplicates;

    let ocr_status_filter = ocr_status();
    let ocr_form_raw = ocr_form_json().trim().to_string();
    let ocr_form_parsed: Result<serde_json::Value, String> = if ocr_form_raw.is_empty() {
        Ok(serde_json::Value::Null)
    } else {
        serde_json::from_str::<serde_json::Value>(&ocr_form_raw)
            .map_err(|e| e.to_string())
            .and_then(|v| {
                if v.is_object() {
                    Ok(v)
                } else {
                    Err("form must be a JSON object".to_string())
                }
            })
    };
    let ocr_create_disabled = ocr_file_key().trim().is_empty() || ocr_form_parsed.is_err();
    let ocr_body: Element = if !want_ocr {
        rsx! {}
    } else {
        match &*ocr.read() {
            Some(None) | None => rsx! {
                div { class: "erp-loading",
                    SkeletonLine { width: "70%".to_string() }
                    SkeletonLine { width: "55%".to_string() }
                }
            },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load OCR jobs: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() && ocr_offset() == 0 => rsx! {
                EmptyState {
                    title: "No OCR jobs".to_string(),
                    description: "Create an intake job from a storage file key.".to_string(),
                }
            },
            Some(Some(Ok(items))) => {
                let has_more = items.len() as i64 > limit;
                let page_items: Vec<OcrJobDto> =
                    items.iter().take(limit as usize).cloned().collect();
                rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("file", "File"),
                            DataTableColumn::new("extracted", "Extraction"),
                            DataTableColumn::new("mis", "Mismatches"),
                            DataTableColumn::new("status", "Status"),
                        ],
                        rows: ocr_table_rows(&page_items),
                        caption: "OCR jobs".to_string(),
                    }
                    div { class: "erp-pager",
                        Button {
                            label: "← Prev".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: ocr_offset() == 0,
                            on_click: move |_| ocr_offset.set((ocr_offset() - limit).max(0)),
                        }
                        span { class: "muted", "Offset {ocr_offset()}" }
                        Button {
                            label: "Next →".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: !has_more,
                            on_click: move |_| ocr_offset.set(ocr_offset() + limit),
                        }
                    }
                    if can_write {
                        div { class: "erp-inline-actions",
                            for j in &page_items {
                                if j.status == "pending" || j.status == "review" {
                                    span { key: "{j.id}",
                                        Button {
                                            label: if confirm_armed() == Some(format!("{}:approve", j.id)) { "Click again to approve".to_string() } else { format!("Approve {}", short_id(&j.id)) },
                                            variant: ButtonVariant::Secondary,
                                            size: ButtonSize::Sm,
                                            on_click: {
                                                let cx = cx.clone();
                                                let id = j.id.clone();
                                                let ocr_handle = ocr_handle;
                                                let duplicates_handle = duplicates_handle;
                                                let mut confirm_armed = confirm_armed;
                                                move |_| {
                                                    let arm_key = format!("{}:approve", id);
                                                    if confirm_armed() != Some(arm_key.clone()) {
                                                        confirm_armed.set(Some(arm_key));
                                                        return;
                                                    }
                                                    confirm_armed.set(None);
                                                    let cx = cx.clone();
                                                    let id = id.clone();
                                                    let mut ocr_handle = ocr_handle;
                                                    let mut duplicates_handle = duplicates_handle;
                                                    spawn(async move {
                                                        match review_ocr_job(&cx, &id, "approve").await {
                                                            Ok(_) => {
                                                                ocr_handle.restart();
                                                                duplicates_handle.restart();
                                                            }
                                                            Err(e) => msg.set(Some(format!("Approve failed: {e}"))),
                                                        }
                                                    });
                                                }
                                            },
                                        }
                                        Button {
                                            label: if confirm_armed() == Some(format!("{}:reject", j.id)) { "Click again to confirm".to_string() } else { format!("Reject {}", short_id(&j.id)) },
                                            variant: ButtonVariant::Ghost,
                                            size: ButtonSize::Sm,
                                            on_click: {
                                                let cx = cx.clone();
                                                let id = j.id.clone();
                                                let ocr_handle = ocr_handle;
                                                let duplicates_handle = duplicates_handle;
                                                let mut confirm_armed = confirm_armed;
                                                move |_| {
                                                    let arm_key = format!("{}:reject", id);
                                                    if confirm_armed() != Some(arm_key.clone()) {
                                                        confirm_armed.set(Some(arm_key));
                                                        return;
                                                    }
                                                    confirm_armed.set(None);
                                                    let cx = cx.clone();
                                                    let id = id.clone();
                                                    let mut ocr_handle = ocr_handle;
                                                    let mut duplicates_handle = duplicates_handle;
                                                    spawn(async move {
                                                        match review_ocr_job(&cx, &id, "reject").await {
                                                            Ok(_) => {
                                                                ocr_handle.restart();
                                                                duplicates_handle.restart();
                                                            }
                                                            Err(e) => msg.set(Some(format!("Reject failed: {e}"))),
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
        }
    };

    let duplicates_body: Element = if !want_ocr {
        rsx! {}
    } else {
        match &*duplicates.read() {
            Some(None) | None => rsx! { SkeletonLine { width: "60%".to_string() } },
            Some(Some(Err(e))) => rsx! {
                div { class: "system-state system-state--error", "Couldn't load duplicates: {e}" }
            },
            Some(Some(Ok(items))) if items.is_empty() => rsx! {
                p { class: "muted", "No duplicate documents detected." }
            },
            Some(Some(Ok(items))) => rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("fp", "Fingerprint"),
                        DataTableColumn::new("n", "Occurrences"),
                        DataTableColumn::new("seen", "Last seen"),
                    ],
                    rows: duplicates_table_rows(items),
                    caption: "Duplicate fingerprints".to_string(),
                }
                p { class: "muted", "Showing first 50 duplicate groups." }
            },
        }
    };

    rsx! {
        section { class: "erp-panel erp-smart-predict",
            h2 { class: "erp-panel-title", "Predict & triage" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            if want_enrol {
                h3 { class: "erp-subhead", "Enrolment board" }
                div { class: "erp-filters",
                    label { r#for: "enrol-band", "Band" }
                    select {
                        id: "enrol-band",
                        value: "{enrol_band_filter}",
                        onchange: move |evt| {
                            enrol_offset.set(0);
                            enrol_band.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "rare", "Rare" }
                        option { value: "low", "Low" }
                        option { value: "med", "Medium" }
                        option { value: "high", "High" }
                    }
                    if can_write {
                        Button {
                            label: "Recompute enrol scores".to_string(),
                            on_click: {
                                let cx = cx.clone();
                                let enrol_handle = enrol_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut enrol_handle = enrol_handle;
                                    spawn(async move {
                                        match enrol_recompute(&cx).await {
                                            Ok(r) => {
                                                msg.set(Some(format!(
                                                    "Recomputed {} enrol scores; {} flagged as top risks.",
                                                    r.recomputed,
                                                    r.top_risks.len()
                                                )));
                                                enrol_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                {enrol_body}
            }
            if want_dropout {
                h3 { class: "erp-subhead", "Dropout risk board" }
                div { class: "erp-filters",
                    label { r#for: "dropout-min", "Min risk (0–1)" }
                    Input {
                        value: dropout_min(),
                        placeholder: "e.g. 0.5".to_string(),
                        on_input: move |v| dropout_min.set(v),
                    }
                    Button {
                        label: "Apply".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: dropout_min_invalid,
                        on_click: move |_| {
                            dropout_offset.set(0);
                            dropout_min_applied.set(dropout_min().trim().to_string());
                        },
                    }
                    if can_write {
                        Button {
                            label: "Recompute dropout scores".to_string(),
                            on_click: {
                                let cx = cx.clone();
                                let dropout_handle = dropout_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut dropout_handle = dropout_handle;
                                    spawn(async move {
                                        match dropout_recompute(&cx).await {
                                            Ok(r) => {
                                                msg.set(Some(format!(
                                                    "Recomputed {} dropout scores; {} flagged as top risks.",
                                                    r.recomputed,
                                                    r.top_risks.len()
                                                )));
                                                dropout_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                if dropout_min_invalid {
                    p { class: "error", "Min risk must be a number between 0 and 1." }
                }
                {dropout_body}
            }
            if want_ptp {
                h3 { class: "erp-subhead", "Promise-to-pay segments" }
                div { class: "erp-filters",
                    label { r#for: "ptp-segment", "Segment" }
                    select {
                        id: "ptp-segment",
                        value: "{ptp_segment_filter}",
                        onchange: move |evt| {
                            ptp_offset.set(0);
                            ptp_segment.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "polite", "Polite" }
                        option { value: "standard", "Standard" }
                        option { value: "human", "Human follow-up" }
                    }
                    if can_write {
                        Button {
                            label: "Recompute PTP scores".to_string(),
                            on_click: {
                                let cx = cx.clone();
                                let ptp_handle = ptp_handle;
                                move |_| {
                                    let cx = cx.clone();
                                    let mut ptp_handle = ptp_handle;
                                    spawn(async move {
                                        match ptp_recompute(&cx).await {
                                            Ok(r) => {
                                                msg.set(Some(format!(
                                                    "Recomputed {} PTP scores; {} flagged as top risks.",
                                                    r.recomputed,
                                                    r.top_risks.len()
                                                )));
                                                ptp_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                {ptp_body}
            }
            if want_triage {
                h3 { class: "erp-subhead", "Grievance triage" }
                if can_write {
                    Card {
                        div { class: "erp-form",
                            Input {
                                value: cls_grievance_id(),
                                placeholder: "Grievance id (UUID, optional)".to_string(),
                                on_input: move |v| cls_grievance_id.set(v),
                            }
                            Input {
                                value: cls_text(),
                                placeholder: "…or free text to classify (optional)".to_string(),
                                on_input: move |v| cls_text.set(v),
                            }
                            Button {
                                label: "Classify & queue".to_string(),
                                disabled: !classify_enabled,
                                on_click: {
                                    let cx = cx.clone();
                                    move |_| {
                                        let cx = cx.clone();
                                        let mut triage_handle = triage_handle;
                                        let gid_raw = cls_grievance_id().trim().to_string();
                                        let text_raw = cls_text().trim().to_string();
                                        spawn(async move {
                                            let body = if gid_raw.is_empty() {
                                                TriageClassifyBody { grievance_id: None, text: Some(text_raw.as_str()) }
                                            } else {
                                                TriageClassifyBody { grievance_id: Some(gid_raw.as_str()), text: None }
                                            };
                                            match triage_classify(&cx, &body).await {
                                                Ok(dto) => {
                                                    last_classify.set(Some(dto));
                                                    cls_grievance_id.set(String::new());
                                                    cls_text.set(String::new());
                                                    triage_handle.restart();
                                                }
                                                Err(e) => msg.set(Some(format!("Classify failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
                if let Some(dto) = last_classify() {
                    div { class: "erp-detail",
                        p { class: "muted",
                            "Classified: {dto.category} · urgency {dto.urgency}"
                        }
                    }
                }
                div { class: "erp-filters",
                    label { r#for: "triage-status", "Status" }
                    select {
                        id: "triage-status",
                        value: "{triage_status_filter}",
                        onchange: move |evt| {
                            triage_offset.set(0);
                            triage_status.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "open", "Open" }
                        option { value: "assigned", "Assigned" }
                        option { value: "resolved", "Resolved" }
                    }
                    label { r#for: "triage-urgency", "Urgency" }
                    select {
                        id: "triage-urgency",
                        value: "{triage_urgency_filter}",
                        onchange: move |evt| {
                            triage_offset.set(0);
                            triage_urgency.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "low", "Low" }
                        option { value: "norm", "Normal" }
                        option { value: "high", "High" }
                    }
                }
                if can_write {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: assignee(),
                            placeholder: "Assignee user id (UUID)".to_string(),
                            on_input: move |v| assignee.set(v),
                        }
                        if !assignee().trim().is_empty() && assignee_len < 8 {
                            p { class: "error", "Assignee must be a user id." }
                        }
                    }
                }
                {triage_body}
            }
            if want_ocr {
                h3 { class: "erp-subhead", "OCR intake" }
                div { class: "erp-filters",
                    label { r#for: "ocr-status", "Status" }
                    select {
                        id: "ocr-status",
                        value: "{ocr_status_filter}",
                        onchange: move |evt| {
                            ocr_offset.set(0);
                            ocr_status.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "pending", "Pending" }
                        option { value: "running", "Running" }
                        option { value: "review", "Review" }
                        option { value: "approved", "Approved" }
                        option { value: "rejected", "Rejected" }
                    }
                }
                if can_write {
                    div { class: "erp-form erp-form--inline",
                        Input {
                            value: ocr_file_key(),
                            placeholder: "File key (storage path)".to_string(),
                            on_input: move |v| ocr_file_key.set(v),
                        }
                        Input {
                            value: ocr_vault_doc(),
                            placeholder: "Vault doc id (optional)".to_string(),
                            on_input: move |v| ocr_vault_doc.set(v),
                        }
                    }
                    div { class: "erp-form",
                        textarea {
                            class: "ds-input erp-json-input",
                            rows: "5",
                            placeholder: r#"Optional form JSON to cross-check, e.g. {{"full_name": "Asha Kumar", "dob": "2012-04-01"}}"#,
                            value: "{ocr_form_json()}",
                            oninput: move |evt| ocr_form_json.set(evt.value()),
                        }
                        if let Err(e) = &ocr_form_parsed {
                            p { class: "error", "Form JSON invalid: {e}" }
                        }
                        Button {
                            label: "Create OCR job".to_string(),
                            disabled: ocr_create_disabled,
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut ocr_handle = ocr_handle;
                                    let mut duplicates_handle = duplicates_handle;
                                    let file_key = ocr_file_key().trim().to_string();
                                    let vault_raw = ocr_vault_doc().trim().to_string();
                                    let parsed = ocr_form_parsed.clone();
                                    spawn(async move {
                                        let vault_doc_id = if vault_raw.chars().count() >= 8 {
                                            Some(vault_raw.as_str())
                                        } else {
                                            None
                                        };
                                        let form = match parsed {
                                            Ok(v) if v.is_object() => Some(v),
                                            _ => None,
                                        };
                                        let body = OcrCreateBody { file_key: &file_key, vault_doc_id, form };
                                        match create_ocr_job(&cx, &body).await {
                                            Ok(_) => {
                                                ocr_file_key.set(String::new());
                                                ocr_vault_doc.set(String::new());
                                                ocr_form_json.set(String::new());
                                                ocr_handle.restart();
                                                duplicates_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("OCR create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                {ocr_body}
                h3 { class: "erp-subhead", "Duplicate documents" }
                {duplicates_body}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_and_percent_labels() {
        assert_eq!(band_for_probability(0.9), "high");
        assert_eq!(band_for_probability(0.6), "med");
        assert_eq!(band_for_probability(0.3), "low");
        assert_eq!(band_for_probability(0.1), "rare");
        assert_eq!(pct_label("0.625"), "62.5%");
        assert_eq!(pct_label("garbage"), "—");
        assert!(valid_min_risk(""));
        assert!(valid_min_risk(" 0.5 "));
        assert!(!valid_min_risk("1.5"));
        assert!(!valid_min_risk("abc"));
    }

    #[test]
    fn ocr_summary_and_mismatch_count() {
        let job = OcrJobDto {
            id: "j1".to_string(),
            tenant_id: "t".to_string(),
            vault_doc_id: None,
            file_key: "docs/Asha Kumar 2012-04-01.pdf".to_string(),
            status: "review".to_string(),
            extracted: serde_json::json!({
                "doc_type": "aadhaar",
                "full_name": "Asha Kumar",
                "dob": "2012-04-01",
                "confidence": 0.9,
            }),
            mismatches: serde_json::json!([{ "field": "dob" }]),
            requested_by: "u".to_string(),
            reviewed_by: None,
            reviewed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let summary = ocr_summary(&job.extracted);
        assert!(summary.contains("aadhaar"), "got: {summary}");
        assert!(summary.contains("Asha Kumar"), "got: {summary}");
        assert_eq!(ocr_mismatch_count(&job), 1);
    }

    #[test]
    fn triage_rows_render_assignee_and_sla() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("cat", "Category")],
                    rows,
                    caption: "Triage queue".to_string(),
                }
            }
        }
        let items = vec![TriageQueueDto {
            id: "q1".to_string(),
            tenant_id: "t".to_string(),
            grievance_id: None,
            category: "fees".to_string(),
            urgency: "high".to_string(),
            assignee: Some("abcd1234-0000".to_string()),
            sla_due: Some("2026-09-14".to_string()),
            status: "assigned".to_string(),
            source_text: None,
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, triage_table_rows(&items));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("fees"), "got: {html}");
        assert!(html.contains("abcd1234"), "got: {html}");
        assert!(html.contains("2026-09-14"), "got: {html}");
    }
}
