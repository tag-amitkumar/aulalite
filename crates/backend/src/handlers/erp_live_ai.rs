// crates/backend/src/handlers/erp_live_ai.rs
//! Phase C: live-session AI + natural-language querying + offline sync.
//!
//! Three feature groups, all deterministic (no network, no model calls):
//!
//! * **Live AI** — teachers upsert per-session transcript segments and
//!   trigger a deterministic extractive summarizer (first sentences +
//!   keyword chapters + action lines). Summaries are readable by any active
//!   tenant member.
//! * **NL queries** — a strict allow-list router maps a free-text question to
//!   ONE of four fixed, parameterized aggregate SQL templates (fee
//!   defaulters / attendance / at-risk / enrolment). Client text is never
//!   interpolated into SQL; every query — including unsupported ones — is
//!   logged to `nl_queries`. Tables are checked via `information_schema` so
//!   a missing aggregate source degrades to an empty result shape instead of
//!   a 500.
//! * **Offline sync** — per-user device snapshots (version-stamped bundle
//!   stubs), an idempotent push queue keyed by (device, payload hash), and a
//!   FIFO sync that resolves each queued op to `applied` or `conflict`
//!   (last-write-wins by `base_version`).
//!
//! Auth shape mirrors `handlers::erp_foundation`: every handler extracts
//! `Extension<RequestContext>` and scopes all reads/writes to `ctx.tenant_id`
//! under RLS via `db::begin_with_context`. Offline endpoints are own-user
//! only by construction — `ctx.user_id` is the only user they ever touch.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Extension, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

// ---------------------------------------------------------------------------
// Pagination + validation helpers (same shape as erp_foundation)
// ---------------------------------------------------------------------------

fn page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(50).clamp(1, 100),
        offset.unwrap_or(0).max(0),
    )
}

fn req_str(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::Validation(format!("{field}_required")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::Validation(format!("{field}_too_long")));
    }
    Ok(trimmed.to_string())
}

fn internal(e: impl ToString) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn parse_json(field: &str, raw: &str) -> Result<Value, ApiError> {
    serde_json::from_str(raw).map_err(|_| ApiError::Internal(format!("invalid {field} json")))
}

// ---------------------------------------------------------------------------
// Auth guards
// ---------------------------------------------------------------------------

fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// Transcripts + summarization: teaching staff only.
fn require_teach(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_teach() || ctx.can_manage_organization() || ctx.can_manage_members() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Summary reads + NL queries + offline sync: any active tenant member.
async fn require_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    let exists: Option<bool> = sqlx::query_scalar(
        "SELECT true FROM tenant_memberships
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'active'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    if exists.unwrap_or(false) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn is_staff(ctx: &RequestContext) -> bool {
    ctx.can_manage_organization() || ctx.can_manage_members() || ctx.can_teach()
}

// ---------------------------------------------------------------------------
// Constants for the deterministic extractive summarizer
// ---------------------------------------------------------------------------

const MAX_SEGMENTS: usize = 2000;
const MAX_SEGMENT_TEXT: usize = 4000;
const MAX_FULL_TEXT: usize = 200_000;
const MAX_SEGMENTS_JSON: usize = 1_000_000;
const SUMMARY_SENTENCES: usize = 3;
const MAX_CHAPTERS: usize = 3;
const MIN_KEYWORD_LEN: usize = 5;
const MAX_ACTIONS: usize = 50;

const ACTION_PREFIXES: &[&str] = &[
    "action:",
    "todo:",
    "homework:",
    "assignment:",
    "follow up:",
    "note:",
];

const STOPWORDS: &[&str] = &[
    "about", "above", "after", "again", "because", "before", "being", "could", "every", "going",
    "their", "there", "these", "thing", "think", "those", "under", "until", "where", "which",
    "while", "would", "should", "really", "actually", "let's", "we're", "that's", "right", "okay",
    "today", "tomorrow", "class", "students",
];

const OP_KINDS: &[&str] = &["quiz_attempt", "progress", "note"];
const MAX_PUSH_OPS: usize = 200;
const MAX_SYNC_OPS: usize = 500;

/// Split on sentence terminators, keeping the punctuation on each sentence.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        cur.push(c);
        if matches!(c, '.' | '!' | '?') {
            let s = cur.trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            cur.clear();
        }
    }
    let rest = cur.trim().to_string();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Extract trimmed segment texts from the stored segments JSON array
/// (objects with a `text` field, or bare strings).
fn segment_texts(segments: &Value) -> Vec<String> {
    segments
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|seg| match seg {
                    Value::String(s) => Some(s.trim().to_string()),
                    Value::Object(_) => seg
                        .get("text")
                        .and_then(Value::as_str)
                        .map(|t| t.trim().to_string()),
                    _ => None,
                })
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The Phase C summarizer: deterministic extractive stub.
/// Returns (summary, chapters, actions, study_guide).
fn summarize_transcript(segments: &Value, full_text: &str) -> (String, Value, Value, String) {
    let mut texts = segment_texts(segments);
    if texts.is_empty() && !full_text.trim().is_empty() {
        texts.push(full_text.trim().to_string());
    }

    // Summary: first N sentences of the combined transcript.
    let combined = texts.join(" ");
    let sents = sentences(&combined);
    let summary = if sents.is_empty() {
        "No transcript content to summarize.".to_string()
    } else {
        sents
            .iter()
            .take(SUMMARY_SENTENCES)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    };

    // Keyword chapters: top-K frequent non-stopword terms (count desc, then
    // alphabetical for determinism), each mapped to the segment indexes that
    // mention it.
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in &texts {
        for w in t.split(|c: char| !c.is_alphanumeric()) {
            let w = w.to_lowercase();
            if w.chars().count() >= MIN_KEYWORD_LEN && !STOPWORDS.contains(&w.as_str()) {
                *counts.entry(w).or_insert(0) += 1;
            }
        }
    }
    let mut keywords: Vec<(String, usize)> = counts.into_iter().collect();
    keywords.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    keywords.truncate(MAX_CHAPTERS);

    let chapters: Vec<Value> = keywords
        .iter()
        .map(|(kw, n)| {
            let idxs: Vec<usize> = texts
                .iter()
                .enumerate()
                .filter(|(_, t)| t.to_lowercase().contains(kw.as_str()))
                .map(|(i, _)| i)
                .collect();
            json!({ "title": kw, "mentions": n, "segment_indexes": idxs })
        })
        .collect();

    // Action lines: segments opening with a known action prefix.
    let mut actions: Vec<Value> = Vec::new();
    for t in &texts {
        let lower = t.to_lowercase();
        if ACTION_PREFIXES.iter().any(|p| lower.starts_with(p)) {
            actions.push(Value::String(t.chars().take(500).collect()));
            if actions.len() >= MAX_ACTIONS {
                break;
            }
        }
    }

    let keyword_list = keywords
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let study_guide = if keyword_list.is_empty() {
        "Review the full transcript and complete the action items.".to_string()
    } else {
        format!(
            "Review: {keyword_list}. Revisit the chapters above and complete the {} action item(s).",
            actions.len()
        )
    };

    (
        summary,
        Value::Array(chapters),
        Value::Array(actions),
        study_guide,
    )
}

// ---------------------------------------------------------------------------
// NL query allow-list router — fixed parameterized aggregate SQL only
// ---------------------------------------------------------------------------

const FEE_DEFAULTERS_SQL: &str = "SELECT status AS label, COUNT(*)::BIGINT AS n, \
COALESCE(SUM(balance), 0)::FLOAT8 AS amount FROM invoices \
WHERE tenant_id = $1 AND balance > 0 AND status IN ('issued', 'partial', 'overdue') \
GROUP BY status ORDER BY status";

const ATTENDANCE_STAFF_SQL: &str = "SELECT COUNT(*)::BIGINT AS records, \
COUNT(DISTINCT user_id)::BIGINT AS users, \
COALESCE(SUM(total_seconds), 0)::BIGINT AS total_seconds FROM attendance \
WHERE tenant_id = $1";

const ATTENDANCE_OWN_SQL: &str = "SELECT COUNT(*)::BIGINT AS records, \
COUNT(DISTINCT user_id)::BIGINT AS users, \
COALESCE(SUM(total_seconds), 0)::BIGINT AS total_seconds FROM attendance \
WHERE tenant_id = $1 AND user_id = $2";

const AT_RISK_SQL: &str = "SELECT level AS label, COUNT(*)::BIGINT AS n \
FROM at_risk_signals WHERE tenant_id = $1 GROUP BY level ORDER BY level";

const ENROLMENT_SQL: &str = "SELECT status AS label, COUNT(*)::BIGINT AS n \
FROM student_profiles WHERE tenant_id = $1 GROUP BY status ORDER BY status";

/// First-match keyword router. The question text NEVER reaches SQL — it only
/// selects one of the fixed templates above.
fn route_intent(question: &str) -> &'static str {
    let l = question.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| l.contains(k));
    if has(&[
        "fee", "default", "invoice", "due", "unpaid", "balance", "payment",
    ]) {
        "fee_defaulters"
    } else if has(&["attendance", "present", "absent"]) {
        "attendance"
    } else if has(&["at-risk", "at risk", "risk", "dropout"]) {
        "at_risk"
    } else if has(&["enrol", "enroll", "admission"]) {
        "enrolment"
    } else {
        "unsupported"
    }
}

async fn table_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
) -> Result<bool, ApiError> {
    let ok: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.tables
          WHERE table_schema = 'public' AND table_name = $1)",
    )
    .bind(name)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(ok.unwrap_or(false))
}

#[derive(Debug, sqlx::FromRow)]
struct FeeDefaulterRow {
    label: String,
    n: i64,
    amount: f64,
}

#[derive(Debug, sqlx::FromRow)]
struct AttendanceRow {
    records: i64,
    users: i64,
    total_seconds: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct LabelCountRow {
    label: String,
    n: i64,
}

fn label_count_json(rows: &[LabelCountRow]) -> Value {
    Value::Array(
        rows.iter()
            .map(|r| json!({ "label": r.label, "count": r.n }))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// DTOs (local to this file)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct TranscriptDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub session_id: Uuid,
    pub lang: String,
    pub segments: Value,
    pub full_text: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct TranscriptRow {
    id: Uuid,
    tenant_id: Uuid,
    session_id: Uuid,
    lang: String,
    segments: String,
    full_text: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl TranscriptRow {
    fn into_dto(self) -> Result<TranscriptDto, ApiError> {
        Ok(TranscriptDto {
            id: self.id,
            tenant_id: self.tenant_id,
            session_id: self.session_id,
            lang: self.lang,
            segments: parse_json("segments", &self.segments)?,
            full_text: self.full_text,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct SummaryDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub session_id: Uuid,
    pub summary: String,
    pub chapters: Value,
    pub actions: Value,
    pub study_guide: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct SummaryRow {
    id: Uuid,
    tenant_id: Uuid,
    session_id: Uuid,
    summary: String,
    chapters: String,
    actions: String,
    study_guide: String,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl SummaryRow {
    fn into_dto(self) -> Result<SummaryDto, ApiError> {
        Ok(SummaryDto {
            id: self.id,
            tenant_id: self.tenant_id,
            session_id: self.session_id,
            summary: self.summary,
            chapters: parse_json("chapters", &self.chapters)?,
            actions: parse_json("actions", &self.actions)?,
            study_guide: self.study_guide,
            status: self.status,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct NlQueryDto {
    pub id: Uuid,
    pub question: String,
    pub intent: String,
    pub sql: String,
    pub rows: Value,
    pub chart: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct SnapshotDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub course_id: Uuid,
    pub version: i32,
    pub bundle: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct SnapshotRow {
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    course_id: Uuid,
    version: i32,
    bundle: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

impl SnapshotRow {
    fn into_dto(self) -> Result<SnapshotDto, ApiError> {
        Ok(SnapshotDto {
            id: self.id,
            tenant_id: self.tenant_id,
            user_id: self.user_id,
            course_id: self.course_id,
            version: self.version,
            bundle: parse_json("bundle", &self.bundle)?,
            created_at: self.created_at,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct PushOpResultDto {
    pub id: Uuid,
    pub op_kind: String,
    pub status: String,
    pub duplicate: bool,
}

#[derive(Debug, Serialize)]
pub struct PushResultDto {
    pub device_id: String,
    pub queued: usize,
    pub results: Vec<PushOpResultDto>,
}

#[derive(Debug, Serialize)]
pub struct SyncOpResultDto {
    pub id: Uuid,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct SyncResultDto {
    pub applied: i64,
    pub conflicts: i64,
    pub results: Vec<SyncOpResultDto>,
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct UpsertTranscript {
    pub session_id: Uuid,
    #[serde(default)]
    pub lang: Option<String>,
    pub segments: Value,
    #[serde(default)]
    pub full_text: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct TranscriptQuery {
    #[serde(default)]
    pub session_id: Option<Uuid>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct SummarizeBody {
    pub session_id: Uuid,
}

#[derive(Deserialize)]
pub struct NlQueryBody {
    pub question: String,
}

#[derive(Deserialize, Default)]
pub struct SnapshotQuery {
    pub course_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct PushBody {
    pub device_id: String,
    pub ops: Vec<PushOp>,
}

#[derive(Deserialize)]
pub struct PushOp {
    pub op_kind: String,
    #[serde(default)]
    pub payload: Option<Value>,
    #[serde(default)]
    pub base_version: Option<i32>,
}

fn payload_hash(payload: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(payload.to_string().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/live-ai/transcripts",
            routing::post(upsert_transcript).get(list_transcripts),
        )
        .route("/v1/live-ai/summarize", routing::post(summarize))
        .route("/v1/live-ai/summary", routing::get(get_summary))
        .route("/v1/nl/query", routing::post(nl_query))
        .route("/v1/offline/snapshot", routing::get(get_snapshot))
        .route("/v1/offline/push", routing::post(push))
        .route("/v1/offline/sync", routing::post(sync))
}

// ---------------------------------------------------------------------------
// Live AI: transcripts
// ---------------------------------------------------------------------------

/// POST /v1/live-ai/transcripts — upsert the whole segment list for a live
/// session (UNIQUE (tenant_id, session_id)). `full_text` defaults to the
/// segment texts joined by newlines when the client does not send one.
async fn upsert_transcript(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<UpsertTranscript>,
) -> Result<Json<TranscriptDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let segs = body
        .segments
        .as_array()
        .ok_or(ApiError::Validation("segments_must_be_array".into()))?;
    if segs.len() > MAX_SEGMENTS {
        return Err(ApiError::Validation("too_many_segments".into()));
    }
    for seg in segs {
        let text = match seg {
            Value::String(t) => t.trim(),
            Value::Object(_) => seg
                .get("text")
                .and_then(Value::as_str)
                .ok_or(ApiError::Validation("segment_text_required".into()))?
                .trim(),
            _ => return Err(ApiError::Validation("segment_shape_invalid".into())),
        };
        if text.chars().count() > MAX_SEGMENT_TEXT {
            return Err(ApiError::Validation("segment_text_too_long".into()));
        }
    }
    if body.segments.to_string().chars().count() > MAX_SEGMENTS_JSON {
        return Err(ApiError::Validation("segments_too_large".into()));
    }
    let full_text = match body.full_text.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => req_str(t, "full_text", MAX_FULL_TEXT)?,
        _ => segment_texts(&body.segments).join("\n"),
    };
    if full_text.chars().count() > MAX_FULL_TEXT {
        return Err(ApiError::Validation("full_text_too_long".into()));
    }
    let lang = match body.lang.as_deref().map(str::trim) {
        None | Some("") => "en".to_string(),
        Some(l) => req_str(l, "lang", 16)?,
    };

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, TranscriptRow>(
        "INSERT INTO live_transcripts (tenant_id, session_id, lang, segments, full_text, created_by)
         VALUES ($1, $2, $3, $4::jsonb, $5, $6)
         ON CONFLICT (tenant_id, session_id) DO UPDATE
            SET lang = EXCLUDED.lang,
                segments = EXCLUDED.segments,
                full_text = EXCLUDED.full_text,
                updated_at = now()
         RETURNING id, tenant_id, session_id, lang, segments::text AS segments,
                   full_text, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.session_id)
    .bind(&lang)
    .bind(body.segments.to_string())
    .bind(&full_text)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into_dto()?))
}

/// GET /v1/live-ai/transcripts?session_id= — one transcript by session, or a
/// paginated tenant-wide list (newest first).
async fn list_transcripts(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<TranscriptQuery>,
) -> Result<Json<Vec<TranscriptDto>>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(q.limit, q.offset);

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if let Some(session_id) = q.session_id {
        let row = sqlx::query_as::<_, TranscriptRow>(
            "SELECT id, tenant_id, session_id, lang, segments::text AS segments,
                    full_text, created_at, updated_at
               FROM live_transcripts
              WHERE tenant_id = $1 AND session_id = $2",
        )
        .bind(tenant)
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        match row {
            Some(r) => vec![r],
            None => Vec::new(),
        }
    } else {
        sqlx::query_as::<_, TranscriptRow>(
            "SELECT id, tenant_id, session_id, lang, segments::text AS segments,
                    full_text, created_at, updated_at
               FROM live_transcripts WHERE tenant_id = $1
              ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(tenant)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    let mut dtos = Vec::with_capacity(rows.len());
    for row in rows {
        dtos.push(row.into_dto()?);
    }
    Ok(Json(dtos))
}

// ---------------------------------------------------------------------------
// Live AI: deterministic extractive summaries
// ---------------------------------------------------------------------------

/// POST /v1/live-ai/summarize {session_id} — run the deterministic extractive
/// stub over the stored transcript and upsert the summary (status 'ready').
async fn summarize(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<SummarizeBody>,
) -> Result<Json<SummaryDto>, ApiError> {
    require_teach(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let transcript = sqlx::query_as::<_, TranscriptRow>(
        "SELECT id, tenant_id, session_id, lang, segments::text AS segments,
                full_text, created_at, updated_at
           FROM live_transcripts WHERE tenant_id = $1 AND session_id = $2",
    )
    .bind(tenant)
    .bind(body.session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;

    let segments = parse_json("segments", &transcript.segments)?;
    let (summary, chapters, actions, study_guide) =
        summarize_transcript(&segments, &transcript.full_text);

    let row = sqlx::query_as::<_, SummaryRow>(
        "INSERT INTO live_summaries (tenant_id, session_id, summary, chapters, actions, study_guide, status)
         VALUES ($1, $2, $3, $4::jsonb, $5::jsonb, $6, 'ready')
         ON CONFLICT (tenant_id, session_id) DO UPDATE
            SET summary = EXCLUDED.summary,
                chapters = EXCLUDED.chapters,
                actions = EXCLUDED.actions,
                study_guide = EXCLUDED.study_guide,
                status = 'ready',
                updated_at = now()
         RETURNING id, tenant_id, session_id, summary, chapters::text AS chapters,
                   actions::text AS actions, study_guide, status, created_at, updated_at",
    )
    .bind(tenant)
    .bind(body.session_id)
    .bind(&summary)
    .bind(chapters.to_string())
    .bind(actions.to_string())
    .bind(&study_guide)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into_dto()?))
}

/// GET /v1/live-ai/summary?session_id= — any active tenant member may read.
async fn get_summary(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<TranscriptQuery>,
) -> Result<Json<SummaryDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let session_id = q
        .session_id
        .ok_or(ApiError::Validation("session_id_required".into()))?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_member(&mut tx, tenant, ctx.user_id).await?;
    let row = sqlx::query_as::<_, SummaryRow>(
        "SELECT id, tenant_id, session_id, summary, chapters::text AS chapters,
                actions::text AS actions, study_guide, status, created_at, updated_at
           FROM live_summaries WHERE tenant_id = $1 AND session_id = $2",
    )
    .bind(tenant)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into_dto()?))
}

// ---------------------------------------------------------------------------
// NL queries
// ---------------------------------------------------------------------------

/// POST /v1/nl/query {question} — allow-list router over fixed parameterized
/// aggregates. Role scoping: staff intents (fee defaulters / at-risk /
/// enrolment) are org-wide and staff-only; attendance is tenant-wide for
/// staff and own-rows-only for everyone else. Every query is logged.
async fn nl_query(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<NlQueryBody>,
) -> Result<Json<NlQueryDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let question = req_str(&body.question, "question", 500)?;
    let staff = is_staff(&ctx);
    let intent = route_intent(&question).to_string();

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_member(&mut tx, tenant, ctx.user_id).await?;

    let mut sql_text = "-- unsupported question: no allow-listed aggregate matched".to_string();
    let mut rows: Value = Value::Array(Vec::new());
    let mut chart: Value = json!({ "type": "empty", "title": intent, "data": [] });

    match intent.as_str() {
        "fee_defaulters" => {
            if !staff {
                return Err(ApiError::Forbidden);
            }
            if table_exists(&mut tx, "invoices").await? {
                let r: Vec<FeeDefaulterRow> = sqlx::query_as(FEE_DEFAULTERS_SQL)
                    .bind(tenant)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(internal)?;
                rows = Value::Array(
                    r.iter()
                        .map(|f| json!({ "label": f.label, "count": f.n, "amount": f.amount }))
                        .collect(),
                );
                chart = json!({ "type": "bar", "title": "fee defaulters by status", "data": rows });
                sql_text = FEE_DEFAULTERS_SQL.to_string();
            }
        }
        "attendance" => {
            if table_exists(&mut tx, "attendance").await? {
                let r: AttendanceRow = if staff {
                    sqlx::query_as(ATTENDANCE_STAFF_SQL)
                        .bind(tenant)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(internal)?
                } else {
                    sqlx::query_as(ATTENDANCE_OWN_SQL)
                        .bind(tenant)
                        .bind(ctx.user_id)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(internal)?
                };
                sql_text = if staff {
                    ATTENDANCE_STAFF_SQL
                } else {
                    ATTENDANCE_OWN_SQL
                }
                .to_string();
                rows = json!([{
                    "records": r.records,
                    "users": r.users,
                    "total_minutes": r.total_seconds / 60,
                }]);
                chart = json!({ "type": "metric", "title": "attendance", "data": rows });
            }
        }
        "at_risk" => {
            if !staff {
                return Err(ApiError::Forbidden);
            }
            if table_exists(&mut tx, "at_risk_signals").await? {
                let r: Vec<LabelCountRow> = sqlx::query_as(AT_RISK_SQL)
                    .bind(tenant)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(internal)?;
                rows = label_count_json(&r);
                chart =
                    json!({ "type": "bar", "title": "at-risk students by level", "data": rows });
                sql_text = AT_RISK_SQL.to_string();
            }
        }
        "enrolment" => {
            if !staff {
                return Err(ApiError::Forbidden);
            }
            if table_exists(&mut tx, "student_profiles").await? {
                let r: Vec<LabelCountRow> = sqlx::query_as(ENROLMENT_SQL)
                    .bind(tenant)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(internal)?;
                rows = label_count_json(&r);
                chart = json!({ "type": "bar", "title": "enrolment by status", "data": rows });
                sql_text = ENROLMENT_SQL.to_string();
            }
        }
        _ => {}
    }

    let (id, created_at): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "INSERT INTO nl_queries (tenant_id, user_id, question, intent, sql_text, rows, chart)
         VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7::jsonb)
         RETURNING id, created_at",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(&question)
    .bind(&intent)
    .bind(sql_text.chars().take(4000).collect::<String>())
    .bind(rows.to_string())
    .bind(chart.to_string())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(Json(NlQueryDto {
        id,
        question,
        intent,
        sql: sql_text,
        rows,
        chart,
        created_at,
    }))
}

// ---------------------------------------------------------------------------
// Offline sync: snapshot / push / sync
// ---------------------------------------------------------------------------

/// GET /v1/offline/snapshot?course_id= — own-user bundle stub; every fetch
/// bumps `version` so devices can detect fresher bundles.
async fn get_snapshot(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<SnapshotQuery>,
) -> Result<Json<SnapshotDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let course_id = q
        .course_id
        .ok_or(ApiError::Validation("course_id_required".into()))?;

    let bundle = json!({
        "course_id": course_id,
        "notes": [],
        "quiz_attempts": [],
        "progress": {},
        "generated_at": chrono::Utc::now().to_rfc3339(),
    });

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_member(&mut tx, tenant, ctx.user_id).await?;
    let row = sqlx::query_as::<_, SnapshotRow>(
        "INSERT INTO offline_snapshots (tenant_id, user_id, course_id, version, bundle)
         VALUES ($1, $2, $3, 1, $4::jsonb)
         ON CONFLICT (tenant_id, user_id, course_id) DO UPDATE
            SET version = offline_snapshots.version + 1,
                bundle = EXCLUDED.bundle,
                updated_at = now()
         RETURNING id, tenant_id, user_id, course_id, version,
                   bundle::text AS bundle, created_at",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(course_id)
    .bind(bundle.to_string())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row.into_dto()?))
}

/// POST /v1/offline/push — queue device ops. Idempotent per
/// (tenant, user, device_id, payload_hash): re-pushing an identical payload
/// from the same device returns the existing row instead of duplicating.
async fn push(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<PushBody>,
) -> Result<Json<PushResultDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;
    let device_id = req_str(&body.device_id, "device_id", 128)?;
    if body.ops.is_empty() {
        return Err(ApiError::Validation("ops_required".into()));
    }
    if body.ops.len() > MAX_PUSH_OPS {
        return Err(ApiError::Validation("too_many_ops".into()));
    }
    let mut ops = Vec::with_capacity(body.ops.len());
    for op in body.ops {
        let kind = op.op_kind.trim();
        if !OP_KINDS.contains(&kind) {
            return Err(ApiError::Validation(format!(
                "invalid op_kind '{kind}' (expected one of {})",
                OP_KINDS.join("/")
            )));
        }
        let payload = op.payload.unwrap_or_else(|| json!({}));
        if !payload.is_object() {
            return Err(ApiError::Validation("payload_must_be_object".into()));
        }
        let base_version = op.base_version.unwrap_or(0);
        if base_version < 0 {
            return Err(ApiError::Validation(
                "base_version_must_be_non_negative".into(),
            ));
        }
        ops.push((kind.to_string(), payload, base_version));
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_member(&mut tx, tenant, ctx.user_id).await?;

    let mut results = Vec::with_capacity(ops.len());
    for (kind, payload, base_version) in ops {
        let hash = payload_hash(&payload);
        let inserted: Option<(Uuid, String)> = sqlx::query_as(
            "INSERT INTO offline_outbox
                (tenant_id, user_id, device_id, op_kind, payload, payload_hash, base_version)
             VALUES ($1, $2, $3, $4, $5::jsonb, $6, $7)
             ON CONFLICT (tenant_id, user_id, device_id, payload_hash) DO NOTHING
             RETURNING id, status",
        )
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(&device_id)
        .bind(&kind)
        .bind(payload.to_string())
        .bind(&hash)
        .bind(base_version)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let (id, status, duplicate) = match inserted {
            Some((id, status)) => (id, status, false),
            None => {
                let (id, status): (Uuid, String) = sqlx::query_as(
                    "SELECT id, status FROM offline_outbox
                      WHERE tenant_id = $1 AND user_id = $2 AND device_id = $3
                        AND payload_hash = $4",
                )
                .bind(tenant)
                .bind(ctx.user_id)
                .bind(&device_id)
                .bind(&hash)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
                (id, status, true)
            }
        };
        results.push(PushOpResultDto {
            id,
            op_kind: kind,
            status,
            duplicate,
        });
    }
    let queued = results.iter().filter(|r| !r.duplicate).count();
    tx.commit().await.map_err(internal)?;
    Ok(Json(PushResultDto {
        device_id,
        queued,
        results,
    }))
}

/// POST /v1/offline/sync — apply this user's queued ops FIFO. For each op,
/// compare `base_version` against the highest applied version for the same
/// entity key (`payload.entity_id`, empty when absent): greater-or-equal is
/// applied (last-write-wins), lower resolves to `conflict`.
async fn sync(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<SyncResultDto>, ApiError> {
    let tenant = active_tenant(&ctx)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    require_member(&mut tx, tenant, ctx.user_id).await?;

    let queued: Vec<(Uuid, String, String, i32)> = sqlx::query_as(
        "SELECT id, op_kind, payload::text AS payload, base_version
           FROM offline_outbox
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'queued'
          ORDER BY created_at ASC, id ASC
          LIMIT $3",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(MAX_SYNC_OPS as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;

    // High-water mark per entity key, read once instead of once per queued op.
    // Ops applied inside this batch update the map in memory, so later ops in
    // the same run still see the versions their predecessors wrote.
    let mut high_water: HashMap<String, i32> = sqlx::query_as::<_, (String, Option<i32>)>(
        "SELECT COALESCE(payload->>'entity_id', '') AS entity_id,
                MAX(base_version) AS max_version
           FROM offline_outbox
          WHERE tenant_id = $1 AND user_id = $2 AND status = 'applied'
          GROUP BY 1",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?
    .into_iter()
    .map(|(entity, max_version)| (entity, max_version.unwrap_or(0)))
    .collect();

    let mut applied: i64 = 0;
    let mut conflicts: i64 = 0;
    let mut results = Vec::with_capacity(queued.len());
    for (id, _kind, payload_raw, base_version) in queued {
        let payload = parse_json("payload", &payload_raw)?;
        let entity = payload
            .get("entity_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let server_version = high_water.get(entity).copied().unwrap_or(0);

        let new_status = if base_version >= server_version {
            applied += 1;
            high_water.insert(entity.to_string(), base_version);
            "applied"
        } else {
            conflicts += 1;
            "conflict"
        };
        sqlx::query(
            "UPDATE offline_outbox
                SET status = $3,
                    applied_at = CASE WHEN $3 = 'applied' THEN now() ELSE applied_at END
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant)
        .bind(new_status)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        results.push(SyncOpResultDto {
            id,
            status: new_status.to_string(),
        });
    }

    tx.commit().await.map_err(internal)?;
    Ok(Json(SyncResultDto {
        applied,
        conflicts,
        results,
    }))
}
