// crates/features-courses/src/erp_smart_ai.rs
//! AulaLite ERP — AI smart panel (Phase A gateway frontend).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_ai_gateway.rs`. Every
//! String id/date field carries `#[serde(default)]` so older or partial
//! payloads keep decoding (same forward-compat stance as `erp_comms`).
//!
//! Sections: providers (CRUD + two-step confirm delete), feature-flag map
//! editor (GET + PUT), content ingest, tutor sessions + ask thread, quiz
//! generation, lesson recommendations and the usage ledger.
//!
//! SSR-safe: no `window`/`web_sys` — all IO goes through `api::fetch_json`.
//!
//! Shell mounting (module not yet declared in lib.rs to keep this file
//! self-contained for review):
//!   pub mod erp_smart_ai;
//!   pub use erp_smart_ai::AiSmartPanel;

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use crate::erp_comms::q;
use design_system::kinetics_ui::{
    DataTable, DataTableColumn, DataTableRow, MetricCard, MetricTone,
};
use design_system::{
    Button, ButtonSize, ButtonVariant, Card, Checkbox, EmptyState, Input, SkeletonLine,
};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// Constants (mirror the backend allow-lists)
// ---------------------------------------------------------------------------

pub const AI_FEATURES: &[&str] = &["tutor", "quizgen", "recommend", "feedback", "summary"];
pub const AI_ROLE_NAMES: &[&str] = &[
    "org_owner",
    "org_admin",
    "teacher",
    "ta",
    "student",
    "parent",
];
pub const AI_PROVIDER_NAMES: &[&str] = &["openai", "azure", "ollama"];

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AiProviderDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub name: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub key_ref: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AiFeatureFlagDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub feature: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub roles: serde_json::Value,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AiChunkDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    pub course_id: Option<String>,
    pub lesson_id: Option<String>,
    #[serde(default)]
    pub chunk_text: String,
    pub source_uri: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AiTutorSessionDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub user_id: String,
    pub course_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq)]
pub struct AiTutorMessageDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub citations: serde_json::Value,
    #[serde(default)]
    pub tokens: i32,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq)]
pub struct AiGenJobDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default)]
    pub status: String,
    pub output: Option<serde_json::Value>,
    #[serde(default)]
    pub requested_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

/// One mock quiz item from `QuizGenResult.items` (backend `MockQuizItem`).
#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct QuizItemDto {
    #[serde(default)]
    pub stem: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub answer: usize,
    #[serde(default)]
    pub bloom: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct IngestResultDto {
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub chunks: Vec<AiChunkDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AskResultDto {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub answer: AiTutorMessageDto,
    #[serde(default)]
    pub citations: serde_json::Value,
    #[serde(default)]
    pub used_chunks: usize,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct QuizGenResultDto {
    #[serde(default)]
    pub job: AiGenJobDto,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub items: Vec<QuizItemDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct RecommendationDto {
    pub course_id: Option<String>,
    pub lesson_id: Option<String>,
    pub source_uri: Option<String>,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub overlap_tags: Vec<String>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct UsageRowDto {
    #[serde(default)]
    pub feature: String,
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub requests: i64,
    #[serde(default)]
    pub tokens_in: i64,
    #[serde(default)]
    pub tokens_out: i64,
    #[serde(default)]
    pub cost_micros: i64,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_ai_providers(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<AiProviderDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/ai/providers?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateProviderBody<'a> {
    pub name: &'a str,
    pub base_url: Option<&'a str>,
    pub model: Option<&'a str>,
    pub key_ref: Option<&'a str>,
    pub active: bool,
}

pub async fn create_ai_provider(
    cx: &ApiContext,
    body: &CreateProviderBody<'_>,
) -> Result<AiProviderDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ai/providers", Some(body)).await
}

/// Backend `PatchProvider` requires the `name` and `active` keys to be
/// present (no `#[serde(default)]` there), so both are concrete fields here.
#[derive(serde::Serialize)]
pub struct PatchProviderBody<'a> {
    pub name: &'a str,
    pub active: bool,
}

pub async fn patch_ai_provider(
    cx: &ApiContext,
    id: &str,
    body: &PatchProviderBody<'_>,
) -> Result<AiProviderDto, ApiError> {
    fetch_json(cx, "PATCH", &format!("/v1/ai/providers/{id}"), Some(body)).await
}

pub async fn delete_ai_provider(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/ai/providers/{id}"), None::<&()>).await
}

pub async fn list_ai_flags(cx: &ApiContext) -> Result<Vec<AiFeatureFlagDto>, ApiError> {
    fetch_json(cx, "GET", "/v1/ai/flags", None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct FlagUpsertBody {
    pub enabled: bool,
    pub roles: Option<Vec<String>>,
}

/// PUT /v1/ai/flags body: `{ "<feature>": {"enabled": bool, "roles": [..]} }`.
/// `BTreeMap` keeps the JSON key order deterministic.
#[derive(serde::Serialize)]
pub struct PutFlagsBody {
    #[serde(flatten)]
    pub flags: std::collections::BTreeMap<String, FlagUpsertBody>,
}

pub async fn put_ai_flags(
    cx: &ApiContext,
    body: &PutFlagsBody,
) -> Result<Vec<AiFeatureFlagDto>, ApiError> {
    fetch_json(cx, "PUT", "/v1/ai/flags", Some(body)).await
}

#[derive(serde::Serialize)]
pub struct IngestBody<'a> {
    pub course_id: Option<&'a str>,
    pub lesson_id: Option<&'a str>,
    pub text: &'a str,
    pub source_uri: Option<&'a str>,
}

pub async fn ai_ingest(
    cx: &ApiContext,
    body: &IngestBody<'_>,
) -> Result<IngestResultDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ai/ingest", Some(body)).await
}

pub async fn list_ai_tutor_sessions(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<AiTutorSessionDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/ai/tutor/sessions?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateTutorSessionBody<'a> {
    pub course_id: Option<&'a str>,
    pub title: Option<&'a str>,
}

pub async fn create_ai_tutor_session(
    cx: &ApiContext,
    body: &CreateTutorSessionBody<'_>,
) -> Result<AiTutorSessionDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ai/tutor/sessions", Some(body)).await
}

pub async fn ask_ai_tutor(
    cx: &ApiContext,
    session_id: &str,
    question: &str,
) -> Result<AskResultDto, ApiError> {
    #[derive(serde::Serialize)]
    struct AskBody<'a> {
        question: &'a str,
    }
    fetch_json(
        cx,
        "POST",
        &format!("/v1/ai/tutor/sessions/{session_id}/ask"),
        Some(&AskBody { question }),
    )
    .await
}

#[derive(serde::Serialize)]
pub struct QuizGenBody<'a> {
    pub course_id: Option<&'a str>,
    pub topic: &'a str,
    pub num: i64,
    pub difficulty: &'a str,
}

pub async fn ai_quizgen(
    cx: &ApiContext,
    body: &QuizGenBody<'_>,
) -> Result<QuizGenResultDto, ApiError> {
    fetch_json(cx, "POST", "/v1/ai/quizgen", Some(body)).await
}

pub async fn ai_recommendations(
    cx: &ApiContext,
    course_id: Option<&str>,
    limit: i64,
) -> Result<Vec<RecommendationDto>, ApiError> {
    let mut path = format!("/v1/ai/recommendations?limit={limit}");
    if let Some(cid) = course_id.map(str::trim).filter(|c| !c.is_empty()) {
        path.push_str(&format!("&course_id={}", q(cid)));
    }
    fetch_json(cx, "GET", &path, None::<&()>).await
}

pub async fn ai_usage(cx: &ApiContext, days: i64) -> Result<Vec<UsageRowDto>, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/ai/usage?days={days}"), None::<&()>).await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Human label for a quiz difficulty (empty = backend default "medium").
pub fn difficulty_label(difficulty: &str) -> &'static str {
    match difficulty.trim() {
        "easy" => "Easy — recall",
        "hard" => "Hard — analyze",
        _ => "Medium — apply",
    }
}

/// Parse a numeric form field into `min..=max`. Empty, non-numeric and
/// out-of-range inputs are all hard errors — the caller renders them via
/// inline `p.error` (no silent fallback).
pub fn parse_count(raw: &str, min: i64, max: i64) -> Result<i64, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("Enter a number.".to_string());
    }
    match t.parse::<i64>() {
        Ok(v) if (min..=max).contains(&v) => Ok(v),
        Ok(v) => Err(format!("Must be between {min} and {max} (got {v}).")),
        Err(_) => Err(format!("\"{t}\" is not a whole number.")),
    }
}

/// Optional UUID form field: blank is allowed (means "no course").
pub fn blank_or_uuid(raw: &str) -> bool {
    let t = raw.trim();
    t.is_empty() || uuid::Uuid::parse_str(t).is_ok()
}

/// Comma-separated roles -> trimmed, deduped vec (empty entries dropped).
pub fn roles_csv_to_vec(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let p = part.trim();
        if !p.is_empty() && !out.iter().any(|e| e == p) {
            out.push(p.to_string());
        }
    }
    out
}

/// True when every csv entry is a known role (empty csv = all roles = valid).
pub fn roles_csv_valid(raw: &str) -> bool {
    roles_csv_to_vec(raw)
        .iter()
        .all(|r| AI_ROLE_NAMES.contains(&r.as_str()))
}

/// The flag's `roles` JSON array as a csv string for the editor input.
pub fn roles_csv(v: &serde_json::Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<&str>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Readable roles summary for tables ("All roles" when the array is empty —
/// the backend treats an empty allow-list as everyone).
pub fn roles_display(v: &serde_json::Value) -> String {
    let csv = roles_csv(v);
    if csv.is_empty() {
        "All roles".to_string()
    } else {
        csv
    }
}

/// "You"/"Tutor" label for a thread message role.
pub fn role_label(role: &str) -> &'static str {
    match role {
        "assistant" => "Tutor",
        "user" => "You",
        _ => "Message",
    }
}

/// Extract "snippet — source_uri" labels from an AskResult citations array.
pub fn citation_labels(citations: &serde_json::Value) -> Vec<String> {
    citations
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let snippet = c
                        .get("snippet")
                        .and_then(|v| v.as_str())
                        .unwrap_or("(no snippet)");
                    match c.get("source_uri").and_then(|v| v.as_str()) {
                        Some(uri) if !uri.is_empty() => format!("{snippet} — {uri}"),
                        _ => snippet.to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn provider_table_rows(items: &[AiProviderDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|p| {
            DataTableRow::new(
                p.id.clone(),
                vec![
                    p.name.clone(),
                    p.model.clone().unwrap_or_default(),
                    p.base_url.clone().unwrap_or_default(),
                    if p.active { "Active" } else { "Inactive" }.to_string(),
                ],
            )
        })
        .collect()
}

pub fn flag_table_rows(items: &[AiFeatureFlagDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|f| {
            DataTableRow::new(
                f.id.clone(),
                vec![
                    f.feature.clone(),
                    if f.enabled { "On" } else { "Off" }.to_string(),
                    roles_display(&f.roles),
                ],
            )
        })
        .collect()
}

pub fn session_table_rows(items: &[AiTutorSessionDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|s| {
            DataTableRow::new(
                s.id.clone(),
                vec![
                    s.title.clone(),
                    s.course_id.clone().unwrap_or_default(),
                    s.created_at.clone(),
                ],
            )
        })
        .collect()
}

pub fn quiz_item_rows(items: &[QuizItemDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let answer_text = q
                .options
                .get(q.answer)
                .cloned()
                .unwrap_or_else(|| q.answer.to_string());
            DataTableRow::new(
                format!("quiz-{i}"),
                vec![
                    q.stem.clone(),
                    q.options.join(" | "),
                    format!("{}. {answer_text}", answer_letter(q.answer)),
                    q.bloom.clone(),
                ],
            )
        })
        .collect()
}

/// 0 -> "A", 1 -> "B", … (wraps past Z defensively).
pub fn answer_letter(index: usize) -> String {
    let letter = (b'A' + (index % 26) as u8) as char;
    letter.to_string()
}

pub fn recommendation_table_rows(items: &[RecommendationDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let source = r
                .lesson_id
                .clone()
                .or_else(|| r.source_uri.clone())
                .or_else(|| r.course_id.clone())
                .unwrap_or_else(|| "(whole corpus)".to_string());
            DataTableRow::new(
                format!("rec-{i}"),
                vec![source, format!("{:.3}", r.score), r.overlap_tags.join(", ")],
            )
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageTotals {
    pub requests: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_micros: i64,
}

/// Sum the per-feature/per-day ledger rows into headline totals.
pub fn usage_totals(rows: &[UsageRowDto]) -> UsageTotals {
    let mut t = UsageTotals::default();
    for r in rows {
        t.requests += r.requests;
        t.tokens_in += r.tokens_in;
        t.tokens_out += r.tokens_out;
        t.cost_micros += r.cost_micros;
    }
    t
}

pub fn usage_rows(rows: &[UsageRowDto]) -> Vec<DataTableRow> {
    rows.iter()
        .map(|r| {
            DataTableRow::new(
                format!("{}-{}", r.feature, r.day),
                vec![
                    r.feature.clone(),
                    r.day.clone(),
                    r.requests.to_string(),
                    r.tokens_in.to_string(),
                    r.tokens_out.to_string(),
                    r.cost_micros.to_string(),
                ],
            )
        })
        .collect()
}

/// One accumulated tutor-thread entry. The gateway exposes no message-history
/// GET, so the client accumulates locally: each successful `ask` appends the
/// user question and the assistant answer (with citations) — send-driven
/// refresh instead of polling.
#[derive(Clone, Debug, PartialEq)]
struct ThreadEntry {
    role: String,
    content: String,
    citations: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

#[component]
fn AiProvidersSection(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let mut name = use_signal(|| "openai".to_string());
    let mut base_url = use_signal(String::new);
    let mut model = use_signal(String::new);
    let mut active = use_signal(|| true);
    let confirm_armed = use_signal(|| None::<String>);

    let providers = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            async move {
                // Fetch one extra row to fix the has_more off-by-one.
                list_ai_providers(&cx, limit + 1, o).await
            }
        }
    });
    let providers_handle = providers;

    let name_sel = name();
    let body: Element = match &*providers.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load AI providers: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No AI providers".to_string(),
                description: "Register an openai/azure/ollama endpoint to begin.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<AiProviderDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Name"),
                        DataTableColumn::new("model", "Model"),
                        DataTableColumn::new("url", "Base URL"),
                        DataTableColumn::new("active", "Status"),
                    ],
                    rows: provider_table_rows(&page_items),
                    caption: "AI providers".to_string(),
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
                        for p in &page_items {
                            span { key: "{p.id}",
                                Button {
                                    label: if p.active { "Deactivate {p.name}".to_string() } else { "Activate {p.name}".to_string() },
                                    variant: ButtonVariant::Secondary,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let (id, pname, new_active) = (p.id.clone(), p.name.clone(), !p.active);
                                        let providers_handle = providers_handle;
                                        move |_| {
                                            let cx = cx.clone();
                                            let (id, pname, new_active) = (id.clone(), pname.clone(), new_active);
                                            let mut providers_handle = providers_handle;
                                            spawn(async move {
                                                let body = PatchProviderBody { name: &pname, active: new_active };
                                                match patch_ai_provider(&cx, &id, &body).await {
                                                    Ok(_) => providers_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Update failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                                Button {
                                    label: if confirm_armed() == Some(p.id.clone()) { "Click again to confirm".to_string() } else { "Delete {p.name}".to_string() },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = p.id.clone();
                                        let providers_handle = providers_handle;
                                        let mut confirm_armed = confirm_armed;
                                        move |_| {
                                            if confirm_armed() != Some(id.clone()) {
                                                confirm_armed.set(Some(id.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut providers_handle = providers_handle;
                                            spawn(async move {
                                                match delete_ai_provider(&cx, &id).await {
                                                    Ok(_) => providers_handle.restart(),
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

    rsx! {
        div { class: "erp-ai-block erp-ai-providers",
            h3 { class: "erp-subhead", "LLM providers" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            {body}
            if can_write {
                Card {
                    div { class: "erp-form erp-form--inline",
                        label { r#for: "ai-provider-name", "Provider" }
                        select {
                            id: "ai-provider-name",
                            value: "{name_sel}",
                            onchange: move |evt| name.set(evt.value()),
                            for n in AI_PROVIDER_NAMES.iter() {
                                option { key: "{n}", value: "{n}", "{n}" }
                            }
                        }
                        Input {
                            value: base_url(),
                            placeholder: "Base URL (optional)".to_string(),
                            on_input: move |v| base_url.set(v),
                        }
                        Input {
                            value: model(),
                            placeholder: "Model (optional)".to_string(),
                            on_input: move |v| model.set(v),
                        }
                        Checkbox {
                            checked: active(),
                            label: "Active".to_string(),
                            on_change: move |v| active.set(v),
                        }
                        Button {
                            label: "Add provider".to_string(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut providers_handle = providers_handle;
                                    let (n, u, m) = (name().trim().to_string(), base_url().trim().to_string(), model().trim().to_string());
                                    spawn(async move {
                                        let body = CreateProviderBody {
                                            name: n.as_str(),
                                            base_url: if u.is_empty() { None } else { Some(u.as_str()) },
                                            model: if m.is_empty() { None } else { Some(m.as_str()) },
                                            key_ref: None,
                                            active: active(),
                                        };
                                        match create_ai_provider(&cx, &body).await {
                                            Ok(_) => {
                                                base_url.set(String::new());
                                                model.set(String::new());
                                                providers_handle.restart();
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
        }
    }
}

#[component]
fn AiFlagsSection(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut enabled = use_signal(|| vec![true; AI_FEATURES.len()]);
    let mut roles = use_signal(|| vec![String::new(); AI_FEATURES.len()]);
    let mut dirty = use_signal(|| false);

    let flags = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_ai_flags(&cx).await }
        }
    });
    let flags_handle = flags;

    // Sync the editor state from the server rows. A missing row means
    // enabled-for-all on the backend, which is exactly the default here.
    use_effect(move || {
        let rows = match &*flags.read() {
            Some(Ok(rows)) => rows.clone(),
            _ => return,
        };
        let mut en = vec![true; AI_FEATURES.len()];
        let mut ro = vec![String::new(); AI_FEATURES.len()];
        for row in rows {
            if let Some(i) = AI_FEATURES.iter().position(|f| *f == row.feature) {
                en[i] = row.enabled;
                ro[i] = roles_csv(&row.roles);
            }
        }
        enabled.set(en);
        roles.set(ro);
        dirty.set(false);
    });

    let flags_body: Element = match &*flags.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "60%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load AI flags: {e}" }
        },
        Some(Ok(items)) => {
            if !can_write {
                return rsx! {
                    DataTable {
                        columns: vec![
                            DataTableColumn::new("feature", "Feature"),
                            DataTableColumn::new("enabled", "Enabled"),
                            DataTableColumn::new("roles", "Roles"),
                        ],
                        rows: flag_table_rows(items),
                        caption: "AI feature flags".to_string(),
                    }
                };
            }
            let enabled_now = enabled.read().clone();
            let roles_now = roles.read().clone();
            let rows: Vec<(usize, &'static str, bool, String)> = AI_FEATURES
                .iter()
                .enumerate()
                .map(|(i, f)| (i, *f, enabled_now[i], roles_now[i].clone()))
                .collect();
            let roles_valid = roles_now.iter().all(|r| roles_csv_valid(r));
            rsx! {
                div { class: "erp-form",
                    for (i, feature, en, ro) in rows {
                        div { key: "{feature}", class: "erp-form--inline",
                            Checkbox {
                                checked: en,
                                label: feature.to_string(),
                                on_change: {
                                    let mut enabled = enabled;
                                    let mut dirty = dirty;
                                    move |v| {
                                        let mut next = enabled();
                                        next[i] = v;
                                        enabled.set(next);
                                        dirty.set(true);
                                    }
                                },
                            }
                            Input {
                                value: ro,
                                placeholder: "Roles csv — empty = all roles".to_string(),
                                on_input: {
                                    let mut roles = roles;
                                    let mut dirty = dirty;
                                    move |v| {
                                        let mut next = roles();
                                        next[i] = v;
                                        roles.set(next);
                                        dirty.set(true);
                                    }
                                },
                            }
                            if !roles_csv_valid(&roles_now[i]) {
                                p { class: "error",
                                    "Unknown role — expected one of: {AI_ROLE_NAMES.join(\"/\")}"
                                }
                            }
                        }
                    }
                    Button {
                        label: "Save flags".to_string(),
                        disabled: !dirty() || !roles_valid,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut flags_handle = flags_handle;
                                let enabled_now = enabled();
                                let roles_now = roles();
                                for (i, feature) in AI_FEATURES.iter().enumerate() {
                                    if !roles_csv_valid(&roles_now[i]) {
                                        msg.set(Some(format!("Invalid roles for {feature}.")));
                                        return;
                                    }
                                }
                                let mut map = std::collections::BTreeMap::new();
                                for (i, feature) in AI_FEATURES.iter().enumerate() {
                                    map.insert(
                                        feature.to_string(),
                                        FlagUpsertBody {
                                            enabled: enabled_now[i],
                                            roles: Some(roles_csv_to_vec(&roles_now[i])),
                                        },
                                    );
                                }
                                spawn(async move {
                                    match put_ai_flags(&cx, &PutFlagsBody { flags: map }).await {
                                        Ok(_) => {
                                            dirty.set(false);
                                            flags_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Save failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
        }
    };

    rsx! {
        div { class: "erp-ai-block erp-ai-flags",
            h3 { class: "erp-subhead", "Feature flags" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            {flags_body}
        }
    }
}

#[component]
fn AiIngestSection() -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut course_id = use_signal(String::new);
    let mut source_uri = use_signal(String::new);
    let mut text = use_signal(String::new);
    let mut last_count = use_signal(|| None::<usize>);

    let course_ok = blank_or_uuid(&course_id());
    rsx! {
        div { class: "erp-ai-block erp-ai-ingest",
            h3 { class: "erp-subhead", "Ingest content" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            Card {
                div { class: "erp-form",
                    Input {
                        value: course_id(),
                        placeholder: "Course id (optional)".to_string(),
                        on_input: move |v| course_id.set(v),
                    }
                    if !course_ok {
                        p { class: "error", "Course id must be a UUID." }
                    }
                    Input {
                        value: source_uri(),
                        placeholder: "Source uri (optional)".to_string(),
                        on_input: move |v| source_uri.set(v),
                    }
                    textarea {
                        class: "ds-input",
                        rows: "8",
                        value: "{text}",
                        placeholder: "Paste course material to index (chunked server-side)…",
                        oninput: move |e| text.set(e.value()),
                    }
                    Button {
                        label: "Ingest".to_string(),
                        disabled: text().trim().is_empty() || !course_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let cid = course_id().trim().to_string();
                                let uri = source_uri().trim().to_string();
                                let body_text = text().trim().to_string();
                                spawn(async move {
                                    let body = IngestBody {
                                        course_id: if cid.is_empty() { None } else { Some(cid.as_str()) },
                                        lesson_id: None,
                                        text: body_text.as_str(),
                                        source_uri: if uri.is_empty() { None } else { Some(uri.as_str()) },
                                    };
                                    match ai_ingest(&cx, &body).await {
                                        Ok(r) => {
                                            last_count.set(Some(r.count));
                                            text.set(String::new());
                                        }
                                        Err(e) => msg.set(Some(format!("Ingest failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                    if let Some(c) = last_count() {
                        p { class: "muted", "Indexed {c} chunks." }
                    }
                }
            }
        }
    }
}

#[component]
fn AiTutorSection() -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let mut title = use_signal(String::new);
    let mut course_id = use_signal(String::new);
    let mut selected = use_signal(|| None::<String>);
    let mut question = use_signal(String::new);
    let mut thread = use_signal(Vec::<ThreadEntry>::new);
    let asking = use_signal(|| false);

    let sessions = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            async move {
                // Fetch one extra row to fix the has_more off-by-one.
                list_ai_tutor_sessions(&cx, limit + 1, o).await
            }
        }
    });
    let sessions_handle = sessions;

    let course_ok = blank_or_uuid(&course_id());
    let selected_display = selected().clone().unwrap_or_default();

    let sessions_body: Element = match &*sessions.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load tutor sessions: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No tutor sessions".to_string(),
                description: "Start a session to ask questions over indexed course material.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<AiTutorSessionDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("title", "Title"),
                        DataTableColumn::new("course", "Course"),
                        DataTableColumn::new("at", "Created"),
                    ],
                    rows: session_table_rows(&page_items),
                    caption: "Tutor sessions".to_string(),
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
                    label { r#for: "ai-tutor-session", "Conversation for session" }
                    select {
                        id: "ai-tutor-session",
                        value: "{selected_display}",
                        onchange: move |evt| {
                            let v = evt.value();
                            selected.set(if v.is_empty() { None } else { Some(v) });
                            thread.set(Vec::new());
                        },
                        option { value: "", "Pick a session…" }
                        for s in &page_items {
                            option { key: "{s.id}", value: "{s.id}", "{s.title}" }
                        }
                    }
                }
            }
        }
    };

    // Render-ready thread entries: (index, role label, content, citations).
    let thread_now = thread().clone();
    let entries: Vec<(usize, &'static str, String, Vec<String>)> = thread_now
        .iter()
        .enumerate()
        .map(|(i, m)| {
            (
                i,
                role_label(&m.role),
                m.content.clone(),
                citation_labels(&m.citations),
            )
        })
        .collect();

    rsx! {
        div { class: "erp-ai-block erp-ai-tutor",
            h3 { class: "erp-subhead", "Tutor" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            Card {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: title(),
                        placeholder: "Session title (optional)".to_string(),
                        on_input: move |v| title.set(v),
                    }
                    Input {
                        value: course_id(),
                        placeholder: "Course id (optional)".to_string(),
                        on_input: move |v| course_id.set(v),
                    }
                    if !course_ok {
                        p { class: "error", "Course id must be a UUID." }
                    }
                    Button {
                        label: "New session".to_string(),
                        disabled: !course_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut sessions_handle = sessions_handle;
                                let t = title().trim().to_string();
                                let cid = course_id().trim().to_string();
                                spawn(async move {
                                    let body = CreateTutorSessionBody {
                                        title: if t.is_empty() { None } else { Some(t.as_str()) },
                                        course_id: if cid.is_empty() { None } else { Some(cid.as_str()) },
                                    };
                                    match create_ai_tutor_session(&cx, &body).await {
                                        Ok(s) => {
                                            selected.set(Some(s.id));
                                            thread.set(Vec::new());
                                            title.set(String::new());
                                            sessions_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {sessions_body}
            if selected().is_some() {
                h3 { class: "erp-subhead", "Conversation" }
                if entries.is_empty() {
                    p { class: "muted", "Ask the first question…" }
                }
                ul { class: "erp-timeline",
                    for (i, who, content, citations) in entries {
                        li { key: "msg-{i}", class: "erp-timeline-item",
                            span { class: "muted", "{who}" }
                            div { "{content}" }
                            if !citations.is_empty() {
                                ul { class: "erp-ai-citations",
                                    for (ci, c) in citations.into_iter().enumerate() {
                                        li { key: "cit-{i}-{ci}", class: "muted", "{c}" }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: question(),
                        placeholder: "Ask a question…".to_string(),
                        on_input: move |v| question.set(v),
                    }
                    Button {
                        label: if asking() { "Thinking…".to_string() } else { "Ask".to_string() },
                        disabled: question().trim().is_empty() || asking(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let Some(session) = selected() else {
                                    msg.set(Some("Pick a session first.".to_string()));
                                    return;
                                };
                                let q_text = question().trim().to_string();
                                if q_text.is_empty() {
                                    return;
                                }
                                let mut asking = asking;
                                let mut thread = thread;
                                let mut question = question;
                                asking.set(true);
                                spawn(async move {
                                    match ask_ai_tutor(&cx, &session, &q_text).await {
                                        Ok(r) => {
                                            // Send-driven refresh: the ask response
                                            // carries the full answer + citations, so
                                            // append locally instead of polling a
                                            // history endpoint the gateway doesn't have.
                                            let mut next = thread();
                                            next.push(ThreadEntry {
                                                role: "user".to_string(),
                                                content: q_text,
                                                citations: serde_json::Value::Null,
                                            });
                                            next.push(ThreadEntry {
                                                role: r.answer.role.clone(),
                                                content: r.answer.content.clone(),
                                                citations: r.answer.citations.clone(),
                                            });
                                            thread.set(next);
                                            question.set(String::new());
                                        }
                                        Err(e) => msg.set(Some(format!("Ask failed: {e}"))),
                                    }
                                    asking.set(false);
                                });
                            }
                        },
                    }
                }
            }
        }
    }
}

#[component]
fn AiQuizGenSection() -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut topic = use_signal(String::new);
    let mut course_id = use_signal(String::new);
    let mut num = use_signal(|| "5".to_string());
    let mut difficulty = use_signal(|| "medium".to_string());
    let mut result = use_signal(|| None::<QuizGenResultDto>);
    let generating = use_signal(|| false);

    let course_ok = blank_or_uuid(&course_id());
    let num_ok = parse_count(&num(), 1, 20).is_ok();
    let difficulty_sel = difficulty();
    let easy_label = difficulty_label("easy");
    let medium_label = difficulty_label("medium");
    let hard_label = difficulty_label("hard");

    let result_body: Element = match result() {
        None => rsx! {},
        Some(r) => rsx! {
            p { class: "muted", "provider {r.provider} — job {r.job.id} ({r.job.status})" }
            DataTable {
                columns: vec![
                    DataTableColumn::new("stem", "Stem"),
                    DataTableColumn::new("options", "Options"),
                    DataTableColumn::new("answer", "Answer"),
                    DataTableColumn::new("bloom", "Bloom"),
                ],
                rows: quiz_item_rows(&r.items),
                caption: "Generated items".to_string(),
            }
        },
    };

    rsx! {
        div { class: "erp-ai-block erp-ai-quizgen",
            h3 { class: "erp-subhead", "Quiz generation" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            Card {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: topic(),
                        placeholder: "Topic".to_string(),
                        on_input: move |v| topic.set(v),
                    }
                    Input {
                        value: course_id(),
                        placeholder: "Course id (optional)".to_string(),
                        on_input: move |v| course_id.set(v),
                    }
                    if !course_ok {
                        p { class: "error", "Course id must be a UUID." }
                    }
                    Input {
                        value: num(),
                        placeholder: "Number of items (1–20, default 5)".to_string(),
                        on_input: move |v| num.set(v),
                    }
                    if !num_ok {
                        p { class: "error", "{parse_count(&num(), 1, 20).unwrap_err()}" }
                    }
                    label { r#for: "ai-quiz-difficulty", "Difficulty" }
                    select {
                        id: "ai-quiz-difficulty",
                        value: "{difficulty_sel}",
                        onchange: move |evt| difficulty.set(evt.value()),
                        option { value: "easy", "{easy_label}" }
                        option { value: "medium", "{medium_label}" }
                        option { value: "hard", "{hard_label}" }
                    }
                    Button {
                        label: if generating() { "Generating…".to_string() } else { "Generate".to_string() },
                        disabled: topic().trim().is_empty() || !course_ok || !num_ok || generating(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let n = match parse_count(&num(), 1, 20) {
                                    Ok(v) => v,
                                    Err(e) => {
                                        msg.set(Some(e));
                                        return;
                                    }
                                };
                                let t = topic().trim().to_string();
                                let cid = course_id().trim().to_string();
                                let d = difficulty().trim().to_string();
                                let mut generating = generating;
                                generating.set(true);
                                spawn(async move {
                                    let body = QuizGenBody {
                                        course_id: if cid.is_empty() { None } else { Some(cid.as_str()) },
                                        topic: t.as_str(),
                                        num: n,
                                        difficulty: d.as_str(),
                                    };
                                    match ai_quizgen(&cx, &body).await {
                                        Ok(r) => result.set(Some(r)),
                                        Err(e) => msg.set(Some(format!("Generate failed: {e}"))),
                                    }
                                    generating.set(false);
                                });
                            }
                        },
                    }
                }
            }
            {result_body}
        }
    }
}

#[component]
fn AiRecommendationsSection() -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut course_id = use_signal(String::new);
    let mut rec_query = use_signal(|| None::<String>);

    let recs = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let requested = rec_query();
            async move {
                match requested {
                    None => Ok(None),
                    Some(cid) => ai_recommendations(&cx, Some(cid.as_str()), 10)
                        .await
                        .map(Some)
                        .map_err(|e| e.to_string()),
                }
            }
        }
    });

    let course_ok = blank_or_uuid(&course_id());
    let body: Element = match &*recs.read() {
        None => rsx! {
            p { class: "muted", "Enter a course id and fetch recommendations." }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load recommendations: {e}" }
        },
        Some(Ok(None)) => rsx! {
            p { class: "muted", "Recommendations appear here after a fetch." }
        },
        Some(Ok(Some(items))) if items.is_empty() => rsx! {
            EmptyState {
                title: "No recommendations".to_string(),
                description: "Ingest content for this course first — recommendations are chunk-based.".to_string(),
            }
        },
        Some(Ok(Some(items))) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("source", "Source"),
                    DataTableColumn::new("score", "Score"),
                    DataTableColumn::new("tags", "Overlap tags"),
                ],
                rows: recommendation_table_rows(items),
                caption: "Recommended next".to_string(),
            }
            p { class: "muted", "Showing top 10." }
        },
    };

    rsx! {
        div { class: "erp-ai-block erp-ai-recommendations",
            h3 { class: "erp-subhead", "Recommendations" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: course_id(),
                    placeholder: "Course id (optional)".to_string(),
                    on_input: move |v| course_id.set(v),
                }
                if !course_ok {
                    p { class: "error", "Course id must be a UUID." }
                }
                Button {
                    label: "Fetch recommendations".to_string(),
                    disabled: !course_ok,
                    on_click: move |_| {
                        let cid = course_id().trim().to_string();
                        if !blank_or_uuid(&cid) {
                            msg.set(Some("Course id must be a UUID.".to_string()));
                            return;
                        }
                        rec_query.set(Some(cid));
                    },
                }
            }
            {body}
        }
    }
}

#[component]
fn AiUsageSection() -> Element {
    let cx = use_api();
    let mut days = use_signal(|| "7".to_string());
    let mut days_committed = use_signal(|| "7".to_string());

    let usage = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let raw = days_committed();
            async move {
                let days = match parse_count(&raw, 1, 90) {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                };
                ai_usage(&cx, days).await.map_err(|e| e.to_string())
            }
        }
    });

    let days_ok = parse_count(&days(), 1, 90).is_ok();
    let committed = days_committed();
    let body: Element = match &*usage.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load usage: {e}" }
        },
        Some(Ok(rows)) if rows.is_empty() => rsx! {
            EmptyState {
                title: "No usage yet".to_string(),
                description: "AI calls land in the ledger as tutor and quizgen run.".to_string(),
            }
        },
        Some(Ok(rows)) => {
            let totals = usage_totals(rows);
            rsx! {
                div { class: "admin-billing-usage-grid",
                    MetricCard {
                        label: "Requests".to_string(),
                        value: totals.requests.to_string(),
                        tone: MetricTone::Info,
                    }
                    MetricCard {
                        label: "Tokens in".to_string(),
                        value: totals.tokens_in.to_string(),
                        tone: MetricTone::Neutral,
                    }
                    MetricCard {
                        label: "Tokens out".to_string(),
                        value: totals.tokens_out.to_string(),
                        tone: MetricTone::Success,
                    }
                    MetricCard {
                        label: "Cost (micros)".to_string(),
                        value: totals.cost_micros.to_string(),
                        tone: MetricTone::Neutral,
                    }
                }
                DataTable {
                    columns: vec![
                        DataTableColumn::new("feature", "Feature"),
                        DataTableColumn::new("day", "Day"),
                        DataTableColumn::new("req", "Requests"),
                        DataTableColumn::new("in", "Tokens in"),
                        DataTableColumn::new("out", "Tokens out"),
                        DataTableColumn::new("cost", "Cost (micros)"),
                    ],
                    rows: usage_rows(rows),
                    caption: "Per-feature, per-day usage".to_string(),
                }
                p { class: "muted", "Last {committed} days." }
            }
        }
    };

    rsx! {
        div { class: "erp-ai-block erp-ai-usage",
            h3 { class: "erp-subhead", "Usage" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: days(),
                    placeholder: "Days (1–90, default 7)".to_string(),
                    on_input: move |v| days.set(v),
                }
                if !days_ok {
                    p { class: "error", "{parse_count(&days(), 1, 90).unwrap_err()}" }
                }
                Button {
                    label: "Apply".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: !days_ok,
                    on_click: move |_| {
                        if let Ok(v) = parse_count(&days(), 1, 90) {
                            days_committed.set(v.to_string());
                        }
                    },
                }
            }
            {body}
        }
    }
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// AI studio: providers, flags, ingest, tutor, quizgen, recommendations, usage.
#[component]
pub fn AiSmartPanel(can_write: bool) -> Element {
    rsx! {
        section { class: "erp-panel erp-smart-ai",
            h2 { class: "erp-panel-title", "AI studio" }
            p { class: "muted",
                "Providers, feature flags, content ingestion, tutor, quiz generation, recommendations and usage."
            }
            AiProvidersSection { can_write }
            AiFlagsSection { can_write }
            AiIngestSection {}
            AiQuizGenSection {}
            AiTutorSection {}
            AiRecommendationsSection {}
            AiUsageSection {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_labels_distinct() {
        assert_eq!(difficulty_label("easy"), "Easy — recall");
        assert_eq!(difficulty_label("medium"), "Medium — apply");
        assert_eq!(difficulty_label(""), "Medium — apply");
        assert_eq!(difficulty_label("hard"), "Hard — analyze");
        assert_ne!(difficulty_label("easy"), difficulty_label("hard"));
    }

    #[test]
    fn parse_count_is_strict() {
        assert_eq!(parse_count("5", 1, 20).unwrap(), 5);
        assert_eq!(parse_count(" 7 ", 1, 90).unwrap(), 7);
        assert!(parse_count("", 1, 20).is_err(), "empty must error");
        assert!(parse_count("abc", 1, 20).is_err(), "text must error");
        assert!(parse_count("0", 1, 20).is_err(), "below range must error");
        assert!(parse_count("21", 1, 20).is_err(), "above range must error");
        assert!(parse_count("5.5", 1, 20).is_err(), "floats must error");
    }

    #[test]
    fn roles_csv_roundtrip_and_validation() {
        assert_eq!(
            roles_csv_to_vec("teacher, ta ,teacher"),
            vec!["teacher", "ta"]
        );
        assert!(roles_csv_to_vec("").is_empty());
        assert!(roles_csv_valid("teacher,student"));
        assert!(roles_csv_valid(""), "empty csv = all roles = valid");
        assert!(!roles_csv_valid("teacher,wizard"));
        let flag_json = serde_json::json!(["teacher", "ta"]);
        assert_eq!(roles_csv(&flag_json), "teacher, ta");
        assert_eq!(roles_display(&flag_json), "teacher, ta");
        assert_eq!(roles_display(&serde_json::json!([])), "All roles");
    }

    #[test]
    fn blank_or_uuid_accepts_only_uuids_or_blank() {
        assert!(blank_or_uuid(""));
        assert!(blank_or_uuid("  "));
        assert!(blank_or_uuid("00000000-0000-0000-0000-000000000001"));
        assert!(!blank_or_uuid("not-a-uuid"));
    }

    #[test]
    fn usage_totals_and_rows_sum_ledger() {
        let rows = vec![
            UsageRowDto {
                feature: "tutor".to_string(),
                day: "2026-09-10".to_string(),
                requests: 3,
                tokens_in: 100,
                tokens_out: 200,
                cost_micros: 7,
            },
            UsageRowDto {
                feature: "quizgen".to_string(),
                day: "2026-09-11".to_string(),
                requests: 2,
                tokens_in: 50,
                tokens_out: 25,
                cost_micros: 3,
            },
        ];
        let t = usage_totals(&rows);
        assert_eq!(t.requests, 5);
        assert_eq!(t.tokens_in, 150);
        assert_eq!(t.tokens_out, 225);
        assert_eq!(t.cost_micros, 10);
        assert_eq!(usage_totals(&[]), UsageTotals::default());

        let table = usage_rows(&rows);
        assert_eq!(table.len(), 2);
        assert_eq!(table[0].id, "tutor-2026-09-10");
        assert!(table[1].cells.contains(&"2".to_string()));
    }

    #[test]
    fn citation_labels_extract_snippets_and_uris() {
        let citations = serde_json::json!([
            {"snippet": "Photosynthesis uses light", "source_uri": "lesson://bio/1"},
            {"snippet": "Only a snippet here"}
        ]);
        let labels = citation_labels(&citations);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0], "Photosynthesis uses light — lesson://bio/1");
        assert_eq!(labels[1], "Only a snippet here");
        assert!(citation_labels(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn quiz_rows_label_answer_letters() {
        let items = vec![QuizItemDto {
            stem: "What is X?".to_string(),
            options: vec!["opt a".to_string(), "opt b".to_string()],
            answer: 1,
            bloom: "remember".to_string(),
        }];
        assert_eq!(answer_letter(0), "A");
        assert_eq!(answer_letter(1), "B");
        let rows = quiz_item_rows(&items);
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].cells[2].contains("B. opt b"),
            "got: {:?}",
            rows[0].cells
        );
        assert!(rows[0].cells[3] == "remember");
    }

    #[test]
    fn provider_and_flag_rows_render() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("name", "Name")],
                    rows,
                    caption: "AI providers".to_string(),
                }
            }
        }
        let providers = vec![AiProviderDto {
            id: "p1".to_string(),
            tenant_id: "t".to_string(),
            name: "openai".to_string(),
            base_url: Some("https://api.openai.com".to_string()),
            model: Some("gpt-4o-mini".to_string()),
            key_ref: None,
            active: true,
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, provider_table_rows(&providers));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("openai"), "got: {html}");
        assert!(html.contains("Active"), "got: {html}");

        let flags = vec![AiFeatureFlagDto {
            id: "f1".to_string(),
            tenant_id: "t".to_string(),
            feature: "tutor".to_string(),
            enabled: false,
            roles: serde_json::json!([]),
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let rows = flag_table_rows(&flags);
        assert_eq!(rows[0].cells[1], "Off");
        assert_eq!(rows[0].cells[2], "All roles");
    }

    #[test]
    fn provider_dto_forward_compat() {
        let p: AiProviderDto = serde_json::from_str(r#"{"name":"ollama","active":true}"#).unwrap();
        assert_eq!(p.name, "ollama");
        assert!(p.active);
        assert!(p.base_url.is_none());
        assert_eq!(p.id, "");
    }
}
