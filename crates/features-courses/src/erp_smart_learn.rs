// crates/features-courses/src/erp_smart_learn.rs
//! AulaLite ERP — smart learning surfaces (`/v1/learn/*`, mirroring
//! `crates/backend/src/handlers/erp_learn_ai.rs`): rubric feedback drafts,
//! adaptive paths, at-risk signals, skill taxonomy + content tagging, micro
//! cards with SM-2 spaced repetition, XP + leaderboard, accessibility
//! alternates and the read-through translation cache.
//!
//! Follows the erp_finance panel conventions: lenient DTO mirrors
//! (`#[serde(default)]` on every field), `limit + 1` pagers, two-step
//! destructive confirms, inline numeric/JSON validation, and pure helpers
//! that stay SSR-testable.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use crate::erp_finance::q;
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;
use serde_json::Value;

const LIST_LIMIT: i64 = 20;

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FeedbackDraftDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub submission_id: String,
    #[serde(default)]
    pub rubric: Value,
    #[serde(default)]
    pub ai_summary: String,
    #[serde(default)]
    pub strengths: Value,
    #[serde(default)]
    pub gaps: Value,
    #[serde(default)]
    pub next: Value,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub teacher_override: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AdaptivePathDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub student_user_id: String,
    #[serde(default)]
    pub course_id: String,
    #[serde(default)]
    pub current_step: i32,
    #[serde(default)]
    pub path: Value,
    #[serde(default)]
    pub mastery: Value,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AtRiskSignalDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub reasons: Value,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub computed_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AtRiskRecomputeResult {
    #[serde(default)]
    pub recomputed: i64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub signals: Vec<AtRiskSignalDto>,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SkillDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SkillTagDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub course_id: String,
    #[serde(default)]
    pub lesson_id: String,
    #[serde(default)]
    pub skill_code: String,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct MicroCardDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub lesson_id: Option<String>,
    #[serde(default)]
    pub front: String,
    #[serde(default)]
    pub back: String,
    #[serde(default)]
    pub media_key: Option<String>,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DueCardDto {
    #[serde(default)]
    pub schedule_id: String,
    #[serde(default)]
    pub card_id: String,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub lesson_id: Option<String>,
    #[serde(default)]
    pub front: String,
    #[serde(default)]
    pub back: String,
    #[serde(default)]
    pub ease: f64,
    #[serde(default)]
    pub interval_days: i32,
    #[serde(default)]
    pub reps: i32,
    #[serde(default)]
    pub lapses: i32,
    #[serde(default)]
    pub due_on: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SrsScheduleDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub card_id: String,
    #[serde(default)]
    pub ease: f64,
    #[serde(default)]
    pub interval_days: i32,
    #[serde(default)]
    pub reps: i32,
    #[serde(default)]
    pub lapses: i32,
    #[serde(default)]
    pub due_on: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct XpAwardDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub points: i64,
    #[serde(default)]
    pub meta: Value,
    #[serde(default)]
    pub dedup_key: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub awarded: bool,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct LeaderboardEntryDto {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub total_xp: i64,
    #[serde(default)]
    pub rank: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct A11yAltDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_asset_id: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct TranslationDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub source_kind: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub source_version: i32,
    #[serde(default)]
    pub target_lang: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub updated_at: String,
}

/// Backend serializes `TranslationReadDto` as the entry fields (flattened)
/// plus `cache_hit`; the flat mirror deserializes the same payload.
#[derive(Clone, Debug, serde::Deserialize, PartialEq, Default)]
pub struct TranslationReadDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub source_kind: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub source_version: i32,
    #[serde(default)]
    pub target_lang: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub cache_hit: bool,
}

impl From<TranslationDto> for TranslationReadDto {
    fn from(t: TranslationDto) -> Self {
        Self {
            id: t.id,
            source_kind: t.source_kind,
            source_id: t.source_id,
            source_version: t.source_version,
            target_lang: t.target_lang,
            text: t.text,
            verified: t.verified,
            updated_at: t.updated_at,
            cache_hit: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
struct DraftFeedbackBody<'a> {
    submission_id: &'a str,
    rubric: &'a Value,
}

pub async fn create_feedback_draft(
    cx: &ApiContext,
    submission_id: &str,
    rubric: &Value,
) -> Result<FeedbackDraftDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/feedback/draft",
        Some(&DraftFeedbackBody {
            submission_id,
            rubric,
        }),
    )
    .await
}

pub async fn approve_feedback_draft(
    cx: &ApiContext,
    id: &str,
) -> Result<FeedbackDraftDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/learn/feedback/{id}/approve"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn send_feedback_draft(cx: &ApiContext, id: &str) -> Result<FeedbackDraftDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/learn/feedback/{id}/send"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn list_adaptive_paths(
    cx: &ApiContext,
    course_id: Option<&str>,
    student_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<AdaptivePathDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(c) = course_id.filter(|c| !c.is_empty()) {
        qstr.push_str(&format!("&course_id={}", q(c)));
    }
    if let Some(s) = student_id.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&student_id={}", q(s)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/adaptive?{qstr}"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct AdaptiveRunBody<'a> {
    course_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    student_id: Option<&'a str>,
}

pub async fn run_adaptive_path(
    cx: &ApiContext,
    course_id: &str,
    student_id: Option<&str>,
) -> Result<AdaptivePathDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/adaptive",
        Some(&AdaptiveRunBody {
            course_id,
            student_id: student_id.filter(|s| !s.is_empty()),
        }),
    )
    .await
}

pub async fn list_at_risk(
    cx: &ApiContext,
    level: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<AtRiskSignalDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(l) = level.filter(|l| !l.is_empty()) {
        qstr.push_str(&format!("&level={}", q(l)));
    }
    fetch_json(cx, "GET", &format!("/v1/learn/at-risk?{qstr}"), None::<&()>).await
}

pub async fn recompute_at_risk(cx: &ApiContext) -> Result<AtRiskRecomputeResult, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/at-risk/recompute",
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn list_skills(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<SkillDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/skills?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateSkillBody<'a> {
    name: &'a str,
    code: &'a str,
    level: i32,
}

pub async fn create_skill(
    cx: &ApiContext,
    name: &str,
    code: &str,
    level: i32,
) -> Result<SkillDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/skills",
        Some(&CreateSkillBody { name, code, level }),
    )
    .await
}

pub async fn delete_skill(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/learn/skills/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
struct TagContentBody<'a> {
    course_id: &'a str,
    lesson_id: &'a str,
    text: &'a str,
}

pub async fn tag_content(
    cx: &ApiContext,
    course_id: &str,
    lesson_id: &str,
    text: &str,
) -> Result<Vec<SkillTagDto>, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/tag",
        Some(&TagContentBody {
            course_id,
            lesson_id,
            text,
        }),
    )
    .await
}

pub async fn list_micro_cards(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<MicroCardDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/micro-cards?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateCardBody<'a> {
    front: &'a str,
    back: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    course_id: Option<&'a str>,
}

pub async fn create_micro_card(
    cx: &ApiContext,
    front: &str,
    back: &str,
    course_id: Option<&str>,
) -> Result<MicroCardDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/micro-cards",
        Some(&CreateCardBody {
            front,
            back,
            course_id: course_id.filter(|c| !c.is_empty()),
        }),
    )
    .await
}

pub async fn list_srs_due(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<DueCardDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/srs/due?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct SrsReviewBody<'a> {
    card_id: &'a str,
    quality: i32,
}

pub async fn srs_review(
    cx: &ApiContext,
    card_id: &str,
    quality: i32,
) -> Result<SrsScheduleDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/srs/review",
        Some(&SrsReviewBody { card_id, quality }),
    )
    .await
}

#[derive(serde::Serialize)]
struct XpBody<'a> {
    kind: &'a str,
    points: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    course_id: Option<&'a str>,
}

pub async fn award_xp(
    cx: &ApiContext,
    kind: &str,
    points: i64,
    course_id: Option<&str>,
) -> Result<XpAwardDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/xp",
        Some(&XpBody {
            kind,
            points,
            course_id: course_id.filter(|c| !c.is_empty()),
        }),
    )
    .await
}

pub async fn list_leaderboard(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<LeaderboardEntryDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/leaderboard?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn list_a11y_alts(
    cx: &ApiContext,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<A11yAltDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(k) = kind.filter(|k| !k.is_empty()) {
        qstr.push_str(&format!("&kind={}", q(k)));
    }
    fetch_json(cx, "GET", &format!("/v1/learn/a11y?{qstr}"), None::<&()>).await
}

pub async fn approve_a11y_alt(cx: &ApiContext, id: &str) -> Result<A11yAltDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/learn/a11y/{id}/approve"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn get_translation(
    cx: &ApiContext,
    source_kind: &str,
    source_id: &str,
    target_lang: &str,
    text: Option<&str>,
) -> Result<TranslationReadDto, ApiError> {
    let mut qstr = format!(
        "source_kind={}&source_id={}&target_lang={}",
        q(source_kind),
        q(source_id),
        q(target_lang)
    );
    if let Some(t) = text.filter(|t| !t.is_empty()) {
        qstr.push_str(&format!("&text={}", q(t)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/learn/translations?{qstr}"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct PutTranslationBody<'a> {
    source_kind: &'a str,
    source_id: &'a str,
    target_lang: &'a str,
    source_version: i32,
    text: &'a str,
    verified: bool,
}

pub async fn put_translation(
    cx: &ApiContext,
    source_kind: &str,
    source_id: &str,
    target_lang: &str,
    source_version: i32,
    text: &str,
    verified: bool,
) -> Result<TranslationDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/learn/translations",
        Some(&PutTranslationBody {
            source_kind,
            source_id,
            target_lang,
            source_version,
            text,
            verified,
        }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

pub fn is_valid_uuid(raw: &str) -> bool {
    uuid::Uuid::parse_str(raw.trim()).is_ok()
}

pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

pub fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let head: String = s.chars().take(n).collect();
        format!("{head}…")
    }
}

pub fn json_pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// The deterministic stub accepts either a bare criteria array or an object
/// with a `criteria` array; anything else is rejected before the round-trip.
pub fn parse_rubric_json(raw: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    if v.is_array() || v.get("criteria").and_then(Value::as_array).is_some() {
        Ok(v)
    } else {
        Err("rubric must be an array or an object with a criteria array".into())
    }
}

pub fn xp_points_valid(raw: &str) -> bool {
    matches!(raw.trim().parse::<i64>(), Ok(n) if (1..=10_000).contains(&n))
}

pub fn skill_level_valid(raw: &str) -> bool {
    matches!(raw.trim().parse::<i32>(), Ok(n) if (1..=10).contains(&n))
}

/// Comma-joined reason codes for the at-risk table.
pub fn reasons_text(reasons: &Value) -> String {
    match reasons.as_array() {
        Some(items) if !items.is_empty() => items
            .iter()
            .map(|r| {
                r.get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("reason")
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        _ => "—".to_string(),
    }
}

pub fn leaderboard_rows(items: &[LeaderboardEntryDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|e| {
            DataTableRow::new(
                e.user_id.clone(),
                vec![
                    e.rank.to_string(),
                    e.display_name.clone(),
                    e.total_xp.to_string(),
                ],
            )
        })
        .collect()
}

/// Cache/generated verdict card for one translation lookup.
pub fn translation_view(t: &TranslationReadDto) -> Element {
    let verdict = if t.cache_hit {
        "Cached translation"
    } else {
        "Generated (deterministic stub)"
    };
    let verified_note = if t.verified {
        " · verified"
    } else {
        " · unverified"
    };
    rsx! {
        Card {
            div { class: "erp-detail",
                p { class: "muted",
                    "{t.source_kind}:{short_id(&t.source_id)} → {t.target_lang} · v{t.source_version}"
                }
                p { class: "muted", "{verdict}{verified_note}" }
                pre { class: "erp-json", "{t.text}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Smart-learning hub: feedback drafts, adaptive paths, at-risk board, skill
/// taxonomy + tagging, micro cards + SRS review, XP + leaderboard, a11y
/// queue and the translation cache.
#[component]
pub fn LearnSmartPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut confirm_armed = use_signal(|| None::<String>);

    // Feedback drafts (local session list — the API has no list endpoint).
    let mut fb_submission = use_signal(String::new);
    let mut fb_rubric = use_signal(String::new);
    let mut drafts = use_signal(Vec::<FeedbackDraftDto>::new);

    // Adaptive paths.
    let mut ad_student = use_signal(String::new);
    let mut ad_course = use_signal(String::new);
    let mut ad_applied_student = use_signal(String::new);
    let mut ad_applied_course = use_signal(String::new);

    // At-risk board.
    let mut ar_level = use_signal(String::new);
    let mut ar_offset = use_signal(|| 0i64);
    let mut ar_result = use_signal(|| None::<AtRiskRecomputeResult>);

    // Skills + tagging.
    let mut skill_name = use_signal(String::new);
    let mut skill_code = use_signal(String::new);
    let mut skill_level = use_signal(String::new);
    let mut tag_course = use_signal(String::new);
    let mut tag_lesson = use_signal(String::new);
    let mut tag_text = use_signal(String::new);
    let mut tag_result = use_signal(|| None::<Vec<SkillTagDto>>);

    // Micro cards + SRS.
    let mut card_front = use_signal(String::new);
    let mut card_back = use_signal(String::new);
    let mut card_course = use_signal(String::new);
    let mut card_offset = use_signal(|| 0i64);

    // XP + leaderboard.
    let mut xp_kind = use_signal(|| "quiz".to_string());
    let mut xp_points = use_signal(String::new);
    let mut xp_course = use_signal(String::new);
    let mut xp_result = use_signal(|| None::<XpAwardDto>);
    let mut lb_offset = use_signal(|| 0i64);

    // A11y queue.
    let mut a11y_kind = use_signal(String::new);
    let mut a11y_offset = use_signal(|| 0i64);

    // Translations.
    let mut tr_kind = use_signal(|| "lesson".to_string());
    let mut tr_source = use_signal(String::new);
    let mut tr_lang = use_signal(|| "hi".to_string());
    let mut tr_text = use_signal(String::new);
    let mut tr_entry = use_signal(|| None::<TranslationDto>);
    let mut tr_hit = use_signal(|| false);

    let adaptive = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (s, c) = (ad_applied_student(), ad_applied_course());
            async move {
                list_adaptive_paths(
                    &cx,
                    if c.is_empty() { None } else { Some(c.as_str()) },
                    if s.is_empty() { None } else { Some(s.as_str()) },
                    50,
                    0,
                )
                .await
            }
        }
    });
    let adaptive_handle = adaptive;

    let at_risk = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (lvl, o) = (ar_level(), ar_offset());
            async move {
                let level = if lvl.is_empty() {
                    None
                } else {
                    Some(lvl.as_str())
                };
                list_at_risk(&cx, level, LIST_LIMIT + 1, o).await
            }
        }
    });
    let at_risk_handle = at_risk;

    let skills = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_skills(&cx, 50, 0).await }
        }
    });
    let skills_handle = skills;

    let cards = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = card_offset();
            async move { list_micro_cards(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let cards_handle = cards;

    let due = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_srs_due(&cx, 50, 0).await }
        }
    });
    let due_handle = due;

    let leaderboard = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = lb_offset();
            async move { list_leaderboard(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let lb_handle = leaderboard;

    let a11y = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (k, o) = (a11y_kind(), a11y_offset());
            async move {
                let kind = if k.is_empty() { None } else { Some(k.as_str()) };
                list_a11y_alts(&cx, kind, LIST_LIMIT + 1, o).await
            }
        }
    });
    let a11y_handle = a11y;

    let lb_rows = use_memo({
        let leaderboard = leaderboard;
        move || match &*leaderboard.read() {
            Some(Ok(items)) => {
                let page: Vec<LeaderboardEntryDto> =
                    items.iter().take(LIST_LIMIT as usize).cloned().collect();
                leaderboard_rows(&page)
            }
            _ => vec![],
        }
    });

    let ad_course_ok = ad_course().trim().is_empty() || is_valid_uuid(&ad_course());
    let ad_student_ok = ad_student().trim().is_empty() || is_valid_uuid(&ad_student());
    let ar_note: Option<String> = ar_result().map(|r| {
        if r.truncated {
            format!("Recomputed {} signals (truncated at 1000).", r.recomputed)
        } else {
            format!("Recomputed {} signals.", r.recomputed)
        }
    });
    let xp_note: Option<String> = xp_result().map(|xp| {
        if xp.awarded {
            format!(
                "Awarded {} XP for {} (dedup {}).",
                xp.points,
                xp.kind,
                short_id(&xp.dedup_key)
            )
        } else {
            "Duplicate event — no additional XP awarded.".to_string()
        }
    });
    let tr_view: Option<TranslationReadDto> = tr_entry().map(|entry| TranslationReadDto {
        cache_hit: tr_hit(),
        ..TranslationReadDto::from(entry)
    });
    let fb_inputs_ok = is_valid_uuid(&fb_submission())
        && !fb_rubric().trim().is_empty()
        && parse_rubric_json(&fb_rubric()).is_ok();
    let tag_inputs_ok = is_valid_uuid(&tag_course())
        && is_valid_uuid(&tag_lesson())
        && !tag_text().trim().is_empty();

    let adaptive_body: Element = match &*adaptive.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load adaptive paths: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No adaptive paths yet — run the engine for a course." }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("student", "Student"),
                    DataTableColumn::new("course", "Course"),
                    DataTableColumn::new("step", "Step"),
                ],
                rows: items
                    .iter()
                    .map(|p| {
                        DataTableRow::new(
                            p.id.clone(),
                            vec![
                                short_id(&p.student_user_id),
                                short_id(&p.course_id),
                                p.current_step.to_string(),
                            ],
                        )
                    })
                    .collect(),
                caption: "Adaptive paths".to_string(),
            }
            if let Some(first) = items.first() {
                pre { class: "erp-json", {json_pretty(&first.path)} }
            }
        },
    };

    let atrisk_body: Element = match &*at_risk.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load at-risk signals: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No at-risk signals".to_string(),
                description: "Run a recompute to scan active students.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            let rows: Vec<DataTableRow> = items
                .iter()
                .take(LIST_LIMIT as usize)
                .map(|s| {
                    DataTableRow::new(
                        s.id.clone(),
                        vec![
                            short_id(&s.student_profile_id),
                            format!("{:.0}", s.score),
                            s.level.clone(),
                            reasons_text(&s.reasons),
                        ],
                    )
                })
                .collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("student", "Student"),
                        DataTableColumn::new("score", "Score"),
                        DataTableColumn::new("level", "Level"),
                        DataTableColumn::new("reasons", "Reasons"),
                    ],
                    rows,
                    caption: "At-risk signals (worst first)".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: ar_offset() == 0,
                        on_click: move |_| ar_offset.set((ar_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {ar_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| ar_offset.set(ar_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let skills_body: Element = match &*skills.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load skills: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No skills yet".to_string(),
                description: "Add taxonomy skills so lessons can be tagged.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("code", "Code"),
                    DataTableColumn::new("name", "Name"),
                    DataTableColumn::new("level", "Level"),
                ],
                rows: items
                    .iter()
                    .map(|s| {
                        DataTableRow::new(
                            s.id.clone(),
                            vec![
                                s.code.clone(),
                                s.name.clone(),
                                s.level.to_string(),
                            ],
                        )
                    })
                    .collect(),
                caption: "Skill taxonomy".to_string(),
            }
            p { class: "muted", "Showing first 50 skills." }
            div { class: "erp-inline-actions",
                for s in items {
                    span { key: "{s.id}",
                        Button {
                            label: if confirm_armed() == Some(format!("skill:{}", s.id)) {
                                "Click again to confirm".to_string()
                            } else {
                                format!("Delete {}", s.code)
                            },
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Sm,
                            on_click: {
                                let cx = cx.clone();
                                let key = format!("skill:{}", s.id);
                                let id = s.id.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let id = id.clone();
                                    let mut skills_handle = skills_handle;
                                    if confirm_armed() != Some(key.clone()) {
                                        confirm_armed.set(Some(key.clone()));
                                        return;
                                    }
                                    confirm_armed.set(None);
                                    spawn(async move {
                                        match delete_skill(&cx, &id).await {
                                            Ok(_) => skills_handle.restart(),
                                            Err(e) => msg.set(Some(format!("Skill delete failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
        },
    };

    let cards_body: Element = match &*cards.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load micro cards: {e}" } },
        Some(Ok(items)) if items.is_empty() && card_offset() == 0 => rsx! {
            EmptyState {
                title: "No micro cards".to_string(),
                description: "Create a card to seed the spaced-repetition deck.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("front", "Front"),
                        DataTableColumn::new("back", "Back"),
                        DataTableColumn::new("course", "Course"),
                        DataTableColumn::new("pos", "Position"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|c| {
                            DataTableRow::new(
                                c.id.clone(),
                                vec![
                                    trunc(&c.front, 40),
                                    trunc(&c.back, 40),
                                    c.course_id
                                        .as_deref()
                                        .map(short_id)
                                        .unwrap_or_else(|| "—".to_string()),
                                    c.position.to_string(),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Micro cards".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: card_offset() == 0,
                        on_click: move |_| card_offset.set((card_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {card_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| card_offset.set(card_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let due_body: Element = match &*due.read() {
        None => rsx! { SkeletonLine { width: "50%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load due cards: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "Nothing due — come back tomorrow." }
        },
        Some(Ok(items)) => rsx! {
            for c in items {
                div { class: "erp-card-row", key: "{c.card_id}",
                    strong { {trunc(&c.front, 70)} }
                    span { class: "muted",
                        "due {c.due_on} · reps {c.reps} · interval {c.interval_days}d"
                    }
                    div { class: "erp-inline-actions",
                        for quality in 0..=5 {
                            Button {
                                label: quality.to_string(),
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let card_id = c.card_id.clone();
                                    let due_handle = due_handle;
                                    move |_| {
                                        let cx = cx.clone();
                                        let card_id = card_id.clone();
                                        let mut due_handle = due_handle;
                                        spawn(async move {
                                            match srs_review(&cx, &card_id, quality).await {
                                                Ok(_) => due_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Review failed: {e}"))),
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

    let lb_body: Element = match &*leaderboard.read() {
        None => rsx! { SkeletonLine { width: "50%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load leaderboard: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No XP recorded yet." }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            let rows = lb_rows();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("rank", "Rank"),
                        DataTableColumn::new("name", "Learner"),
                        DataTableColumn::new("xp", "Total XP"),
                    ],
                    rows,
                    caption: "Leaderboard".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: lb_offset() == 0,
                        on_click: move |_| lb_offset.set((lb_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {lb_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| lb_offset.set(lb_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let a11y_body: Element = match &*a11y.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load a11y alternates: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "A11y queue is empty".to_string(),
                description: "Caption, alt-text, transcript and translation drafts queue here.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("kind", "Kind"),
                        DataTableColumn::new("lang", "Lang"),
                        DataTableColumn::new("status", "Status"),
                        DataTableColumn::new("text", "Text"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|a| {
                            DataTableRow::new(
                                a.id.clone(),
                                vec![
                                    a.kind.clone(),
                                    a.lang.clone(),
                                    a.status.clone(),
                                    trunc(&a.text, 48),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Accessibility alternates".to_string(),
                }
                div { class: "erp-inline-actions",
                    for a in items.iter().filter(|a| a.status != "approved") {
                        span { key: "{a.id}",
                            Button {
                                label: format!("Approve {}", a.kind),
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = a.id.clone();
                                    let a11y_handle = a11y_handle;
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut a11y_handle = a11y_handle;
                                        spawn(async move {
                                            match approve_a11y_alt(&cx, &id).await {
                                                Ok(_) => a11y_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Approve failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: a11y_offset() == 0,
                        on_click: move |_| a11y_offset.set((a11y_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {a11y_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| a11y_offset.set(a11y_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    rsx! {
        section { class: "erp-panel erp-smart-learn",
            h2 { class: "erp-panel-title", "Learn · Smart AI" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }

            if can_write {
                h3 { class: "erp-subhead", "Rubric feedback drafts" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: fb_submission(),
                        placeholder: "Submission id (UUID)".to_string(),
                        on_input: move |v| fb_submission.set(v),
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 5,
                        value: "{fb_rubric}",
                        placeholder: "[{{\"label\":\"Depth\",\"score\":4,\"max\":5}}]",
                        oninput: move |e| fb_rubric.set(e.value()),
                    }
                    if !fb_rubric().trim().is_empty() && parse_rubric_json(&fb_rubric()).is_err() {
                        p { class: "error",
                            "Rubric must be JSON — a criteria array or an object with a criteria array."
                        }
                    }
                    Button {
                        label: "Generate draft".to_string(),
                        disabled: !fb_inputs_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let sub = fb_submission().trim().to_string();
                                let rubric = parse_rubric_json(&fb_rubric()).unwrap_or(Value::Null);
                                spawn(async move {
                                    match create_feedback_draft(&cx, &sub, &rubric).await {
                                        Ok(dto) => {
                                            fb_submission.set(String::new());
                                            fb_rubric.set(String::new());
                                            drafts.with_mut(|v| v.insert(0, dto));
                                        }
                                        Err(e) => msg.set(Some(format!("Draft failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                if drafts().is_empty() {
                    p { class: "muted",
                        "Drafts generated in this session appear here (the API exposes create/approve/send, not a list)."
                    }
                }
                for d in drafts() {
                    div { class: "erp-card-row", key: "{d.id}",
                        strong { {trunc(&d.ai_summary, 90)} }
                        span { class: "muted",
                            "submission {short_id(&d.submission_id)} · status {d.status} · confidence {d.confidence}"
                        }
                        div { class: "erp-inline-actions",
                            Button {
                                label: "Approve".to_string(),
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                disabled: d.status != "draft",
                                on_click: {
                                    let cx = cx.clone();
                                    let id = d.id.clone();
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        spawn(async move {
                                            match approve_feedback_draft(&cx, &id).await {
                                                Ok(updated) => drafts.with_mut(|v| {
                                                    if let Some(slot) = v.iter_mut().find(|x| x.id == updated.id) {
                                                        *slot = updated;
                                                    }
                                                }),
                                                Err(e) => msg.set(Some(format!("Approve failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                            Button {
                                label: "Send".to_string(),
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                disabled: d.status != "approved",
                                on_click: {
                                    let cx = cx.clone();
                                    let id = d.id.clone();
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        spawn(async move {
                                            match send_feedback_draft(&cx, &id).await {
                                                Ok(updated) => drafts.with_mut(|v| {
                                                    if let Some(slot) = v.iter_mut().find(|x| x.id == updated.id) {
                                                        *slot = updated;
                                                    }
                                                }),
                                                Err(e) => msg.set(Some(format!("Send failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }

                h3 { class: "erp-subhead", "At-risk board" }
                div { class: "erp-filters",
                    label { r#for: "ar-level", "Level" }
                    select {
                        id: "ar-level",
                        value: "{ar_level()}",
                        onchange: move |evt| {
                            ar_offset.set(0);
                            ar_level.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "none", "None" }
                        option { value: "watch", "Watch" }
                        option { value: "support", "Support" }
                        option { value: "urgent", "Urgent" }
                    }
                    Button {
                        label: "Recompute".to_string(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut at_risk_handle = at_risk_handle;
                                spawn(async move {
                                    match recompute_at_risk(&cx).await {
                                        Ok(r) => {
                                            ar_result.set(Some(r));
                                            at_risk_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                if let Some(note) = ar_note {
                    p { class: "muted", "{note}" }
                }
                {atrisk_body}
            }

            h3 { class: "erp-subhead", "Adaptive paths" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: ad_student(),
                    placeholder: "Student id (UUID, optional)".to_string(),
                    on_input: move |v| ad_student.set(v),
                }
                Input {
                    value: ad_course(),
                    placeholder: "Course id (UUID, optional filter)".to_string(),
                    on_input: move |v| ad_course.set(v),
                }
                if !ad_student_ok {
                    p { class: "error", "Student id must be a UUID." }
                }
                if !ad_course_ok {
                    p { class: "error", "Course id must be a UUID." }
                }
                Button {
                    label: "View paths".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: !ad_student_ok || !ad_course_ok,
                    on_click: move |_| {
                        ad_applied_student.set(ad_student().trim().to_string());
                        ad_applied_course.set(ad_course().trim().to_string());
                    },
                }
                if can_write {
                    Button {
                        label: "Run engine".to_string(),
                        size: ButtonSize::Sm,
                        disabled: ad_course().trim().is_empty() || !is_valid_uuid(&ad_course()) || !ad_student_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let course = ad_course().trim().to_string();
                                let student = ad_student().trim().to_string();
                                let mut adaptive_handle = adaptive_handle;
                                spawn(async move {
                                    let s = if student.is_empty() { None } else { Some(student.as_str()) };
                                    match run_adaptive_path(&cx, &course, s).await {
                                        Ok(_) => {
                                            ad_applied_student.set(student);
                                            ad_applied_course.set(course);
                                            adaptive_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Adaptive run failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {adaptive_body}

            if can_write {
                h3 { class: "erp-subhead", "Skill taxonomy" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: skill_name(),
                        placeholder: "Skill name".to_string(),
                        on_input: move |v| skill_name.set(v),
                    }
                    Input {
                        value: skill_code(),
                        placeholder: "Code (e.g. fractions)".to_string(),
                        on_input: move |v| skill_code.set(v),
                    }
                    Input {
                        value: skill_level(),
                        placeholder: "Level 1-10 (default 1)".to_string(),
                        on_input: move |v| skill_level.set(v),
                    }
                    if !skill_level().trim().is_empty() && !skill_level_valid(&skill_level()) {
                        p { class: "error", "Level must be an integer between 1 and 10." }
                    }
                    Button {
                        label: "Add skill".to_string(),
                        disabled: skill_name().trim().is_empty()
                            || skill_code().trim().is_empty()
                            || (!skill_level().trim().is_empty() && !skill_level_valid(&skill_level())),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let (n, c) = (skill_name().trim().to_string(), skill_code().trim().to_string());
                                let lvl = if skill_level().trim().is_empty() {
                                    1
                                } else {
                                    skill_level().trim().parse::<i32>().unwrap_or(1)
                                };
                                let mut skills_handle = skills_handle;
                                spawn(async move {
                                    match create_skill(&cx, &n, &c, lvl).await {
                                        Ok(_) => {
                                            skill_name.set(String::new());
                                            skill_code.set(String::new());
                                            skill_level.set(String::new());
                                            skills_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Skill create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                {skills_body}
                h3 { class: "erp-subhead", "Tag content" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: tag_course(),
                        placeholder: "Course id (UUID)".to_string(),
                        on_input: move |v| tag_course.set(v),
                    }
                    Input {
                        value: tag_lesson(),
                        placeholder: "Lesson id (UUID)".to_string(),
                        on_input: move |v| tag_lesson.set(v),
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 4,
                        value: "{tag_text}",
                        placeholder: "Lesson text to scan for skill keywords",
                        oninput: move |e| tag_text.set(e.value()),
                    }
                    Button {
                        label: "Tag lesson".to_string(),
                        disabled: !tag_inputs_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let (c, l) = (tag_course().trim().to_string(), tag_lesson().trim().to_string());
                                let t = tag_text().trim().to_string();
                                spawn(async move {
                                    match tag_content(&cx, &c, &l, &t).await {
                                        Ok(list) => {
                                            tag_result.set(Some(list));
                                            tag_text.set(String::new());
                                        }
                                        Err(e) => msg.set(Some(format!("Tagging failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                if let Some(tags) = tag_result() {
                    if tags.is_empty() {
                        p { class: "muted", "No skill keywords found in the text." }
                    } else {
                        DataTable {
                            columns: vec![
                                DataTableColumn::new("code", "Skill"),
                                DataTableColumn::new("weight", "Weight"),
                            ],
                            rows: tags
                                .iter()
                                .map(|t| {
                                    DataTableRow::new(
                                        t.id.clone(),
                                        vec![t.skill_code.clone(), format!("{:.0}", t.weight)],
                                    )
                                })
                                .collect(),
                            caption: "Content skill tags".to_string(),
                        }
                    }
                }
            }

            h3 { class: "erp-subhead", "Micro cards" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: card_front(),
                    placeholder: "Front".to_string(),
                    on_input: move |v| card_front.set(v),
                }
                Input {
                    value: card_back(),
                    placeholder: "Back".to_string(),
                    on_input: move |v| card_back.set(v),
                }
                Input {
                    value: card_course(),
                    placeholder: "Course id (UUID, optional)".to_string(),
                    on_input: move |v| card_course.set(v),
                }
                if !card_course().trim().is_empty() && !is_valid_uuid(&card_course()) {
                    p { class: "error", "Course id must be a UUID." }
                }
                Button {
                    label: "Add card".to_string(),
                    disabled: card_front().trim().is_empty()
                        || card_back().trim().is_empty()
                        || (!card_course().trim().is_empty() && !is_valid_uuid(&card_course())),
                    on_click: {
                        let cx = cx.clone();
                        move |_| {
                            let cx = cx.clone();
                            let (f, b) = (card_front().trim().to_string(), card_back().trim().to_string());
                            let c = card_course().trim().to_string();
                            let mut cards_handle = cards_handle;
                            spawn(async move {
                                let c_opt = if c.is_empty() { None } else { Some(c.as_str()) };
                                match create_micro_card(&cx, &f, &b, c_opt).await {
                                    Ok(_) => {
                                        card_front.set(String::new());
                                        card_back.set(String::new());
                                        cards_handle.restart();
                                    }
                                    Err(e) => msg.set(Some(format!("Card create failed: {e}"))),
                                }
                            });
                        }
                    },
                }
            }
            {cards_body}

            h3 { class: "erp-subhead", "SRS — due today" }
            {due_body}

            h3 { class: "erp-subhead", "XP" }
            div { class: "erp-form erp-form--inline",
                label { r#for: "xp-kind", "Kind" }
                select {
                    id: "xp-kind",
                    value: "{xp_kind()}",
                    onchange: move |evt| xp_kind.set(evt.value()),
                    option { value: "quiz", "Quiz" }
                    option { value: "micro", "Micro" }
                    option { value: "streak", "Streak" }
                }
                Input {
                    value: xp_points(),
                    placeholder: "Points (1-10000)".to_string(),
                    on_input: move |v| xp_points.set(v),
                }
                Input {
                    value: xp_course(),
                    placeholder: "Course id (UUID, optional)".to_string(),
                    on_input: move |v| xp_course.set(v),
                }
                if !xp_points().trim().is_empty() && !xp_points_valid(&xp_points()) {
                    p { class: "error", "Points must be an integer between 1 and 10000." }
                }
                if !xp_course().trim().is_empty() && !is_valid_uuid(&xp_course()) {
                    p { class: "error", "Course id must be a UUID." }
                }
                Button {
                    label: "Award XP".to_string(),
                    disabled: !xp_points_valid(&xp_points())
                        || (!xp_course().trim().is_empty() && !is_valid_uuid(&xp_course())),
                    on_click: {
                        let cx = cx.clone();
                        move |_| {
                            let cx = cx.clone();
                            let kind = xp_kind().trim().to_string();
                            let points = xp_points().trim().parse::<i64>().unwrap_or(0);
                            let course = xp_course().trim().to_string();
                            let mut lb_handle = lb_handle;
                            spawn(async move {
                                let c = if course.is_empty() { None } else { Some(course.as_str()) };
                                match award_xp(&cx, &kind, points, c).await {
                                    Ok(dto) => {
                                        xp_result.set(Some(dto));
                                        xp_points.set(String::new());
                                        lb_handle.restart();
                                    }
                                    Err(e) => msg.set(Some(format!("XP award failed: {e}"))),
                                }
                            });
                        }
                    },
                }
            }
            if let Some(note) = xp_note {
                p { class: "muted", "{note}" }
            }
            {lb_body}

            if can_write {
                h3 { class: "erp-subhead", "Accessibility queue" }
                div { class: "erp-filters",
                    label { r#for: "a11y-kind", "Kind" }
                    select {
                        id: "a11y-kind",
                        value: "{a11y_kind()}",
                        onchange: move |evt| {
                            a11y_offset.set(0);
                            a11y_kind.set(evt.value());
                        },
                        option { value: "", "All" }
                        option { value: "caption", "Captions" }
                        option { value: "alttext", "Alt text" }
                        option { value: "transcript", "Transcripts" }
                        option { value: "translation", "Translations" }
                    }
                }
                {a11y_body}

                h3 { class: "erp-subhead", "Translations" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: tr_kind(),
                        placeholder: "Source kind (e.g. lesson)".to_string(),
                        on_input: move |v| tr_kind.set(v),
                    }
                    Input {
                        value: tr_source(),
                        placeholder: "Source id (UUID)".to_string(),
                        on_input: move |v| tr_source.set(v),
                    }
                    Input {
                        value: tr_lang(),
                        placeholder: "Target lang (e.g. hi)".to_string(),
                        on_input: move |v| tr_lang.set(v),
                    }
                    if !tr_source().trim().is_empty() && !is_valid_uuid(&tr_source()) {
                        p { class: "error", "Source id must be a UUID." }
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 3,
                        value: "{tr_text}",
                        placeholder: "Source text (required on a cache miss; also used to verify)",
                        oninput: move |e| tr_text.set(e.value()),
                    }
                    div { class: "erp-inline-actions",
                        Button {
                            label: "Fetch".to_string(),
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Sm,
                            disabled: tr_kind().trim().is_empty()
                                || !is_valid_uuid(&tr_source())
                                || tr_lang().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let kind = tr_kind().trim().to_string();
                                    let source = tr_source().trim().to_string();
                                    let lang = tr_lang().trim().to_string();
                                    let text = tr_text().trim().to_string();
                                    spawn(async move {
                                        let t = if text.is_empty() { None } else { Some(text.as_str()) };
                                        match get_translation(&cx, &kind, &source, &lang, t).await {
                                            Ok(r) => {
                                                tr_entry.set(Some(TranslationDto {
                                                    id: r.id,
                                                    source_kind: r.source_kind,
                                                    source_id: r.source_id,
                                                    source_version: r.source_version,
                                                    target_lang: r.target_lang,
                                                    text: r.text,
                                                    verified: r.verified,
                                                    updated_at: r.updated_at,
                                                }));
                                                tr_hit.set(r.cache_hit);
                                            }
                                            Err(e) => msg.set(Some(format!("Lookup failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                        Button {
                            label: "Mark verified".to_string(),
                            size: ButtonSize::Sm,
                            disabled: tr_entry().is_none() || tr_text().trim().is_empty(),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let kind = tr_kind().trim().to_string();
                                    let source = tr_source().trim().to_string();
                                    let lang = tr_lang().trim().to_string();
                                    let text = tr_text().trim().to_string();
                                    let version = tr_entry().as_ref().map(|e| e.source_version).unwrap_or(1);
                                    spawn(async move {
                                        match put_translation(&cx, &kind, &source, &lang, version, &text, true).await {
                                            Ok(dto) => {
                                                tr_entry.set(Some(dto));
                                                tr_hit.set(true);
                                                msg.set(None);
                                            }
                                            Err(e) => msg.set(Some(format!("Verify failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
                if let Some(view) = tr_view {
                    {translation_view(&view)}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubric_json_validation() {
        assert!(parse_rubric_json(r#"[{"label":"Depth","score":4,"max":5}]"#).is_ok());
        assert!(parse_rubric_json(r#"{"criteria":[]}"#).is_ok());
        assert!(parse_rubric_json(r#"{"nope":1}"#).is_err());
        assert!(parse_rubric_json("not json").is_err());
    }

    #[test]
    fn numeric_validators() {
        assert!(xp_points_valid("10"));
        assert!(xp_points_valid("10000"));
        assert!(!xp_points_valid("0"));
        assert!(!xp_points_valid("10001"));
        assert!(!xp_points_valid("x"));
        assert!(skill_level_valid("1"));
        assert!(skill_level_valid("10"));
        assert!(!skill_level_valid("0"));
        assert!(!skill_level_valid("11"));
    }

    #[test]
    fn reasons_join_codes() {
        let reasons: Value =
            serde_json::from_str(r#"[{"code":"attendance_low"},{"code":"fees_overdue"}]"#).unwrap();
        assert_eq!(reasons_text(&reasons), "attendance_low, fees_overdue");
        assert_eq!(reasons_text(&Value::Null), "—");
    }

    #[test]
    fn translation_view_renders_cache_verdict() {
        fn app(t: TranslationReadDto) -> Element {
            translation_view(&t)
        }
        let t = TranslationReadDto {
            source_kind: "lesson".to_string(),
            source_id: "0b9e6b1e-1111-2222-3333-444455556666".to_string(),
            target_lang: "hi".to_string(),
            source_version: 1,
            text: "[HI] INTRODUCTION TO FRACTIONS".to_string(),
            verified: false,
            cache_hit: false,
            ..Default::default()
        };
        let mut vdom = VirtualDom::new_with_props(app, t);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Generated (deterministic stub)"),
            "got: {html}"
        );
        assert!(html.contains("FRACTIONS"), "got: {html}");
    }
}
