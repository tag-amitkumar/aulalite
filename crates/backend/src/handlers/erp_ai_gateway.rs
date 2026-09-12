// crates/backend/src/handlers/erp_ai_gateway.rs
//! Phase A AI gateway: tenant LLM providers, per-feature AI flags, RAG-lite
//! content ingestion, tutor sessions with citation-backed retrieval,
//! deterministic quiz generation, chunk-based lesson recommendations and the
//! usage ledger.
//!
//! Auth shape mirrors `handlers::erp_foundation`: every handler extracts
//! `Extension<RequestContext>` (built by the auth middleware) and scopes all
//! reads/writes to `ctx.tenant_id` under RLS via `db::begin_with_context`.
//! Provider/flag/usage administration requires `OrganizationManage` or
//! `IntegrationsManage`; content ingestion + quiz generation require staff
//! (`OrganizationManage` / `Teach`); the learner surfaces (tutor,
//! recommendations) admit `Learn` or `Teach`.
//!
//! Provider seam: handlers talk to the `LlmClient` trait only. MVP always
//! constructs the deterministic `MockLlm` (no network, ever — including
//! tests); Phase B plugs a real openai/azure/ollama HTTP client into
//! `select_client` once key material can be resolved from `key_ref`.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

// ---------------------------------------------------------------------------
// Pagination + validation helpers (erp_foundation pattern)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct Pagination {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn page(q: &Pagination) -> (i64, i64) {
    (
        q.limit.unwrap_or(50).clamp(1, 100),
        q.offset.unwrap_or(0).max(0),
    )
}

fn req_text(value: &str, field: &str, max_chars: usize) -> Result<String, ApiError> {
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

/// Map Postgres integrity errors to stable API errors (unique violations on
/// `(tenant_id, name)` become 409 `already_exists`).
fn integrity_err(e: sqlx::Error, on_delete: bool) -> ApiError {
    if let sqlx::Error::Database(dbe) = &e {
        match dbe.code().as_deref() {
            Some("23505") => return ApiError::Conflict("already_exists".into()),
            Some("23503") if on_delete => return ApiError::Conflict("still_referenced".into()),
            Some("23503") => return ApiError::Validation("reference_not_found".into()),
            _ => {}
        }
    }
    internal(e)
}

// ---------------------------------------------------------------------------
// Auth guards (capabilities via core-types through RequestContext)
// ---------------------------------------------------------------------------

fn active_tenant(ctx: &RequestContext) -> Result<Uuid, ApiError> {
    ctx.tenant_id.ok_or(ApiError::Forbidden)
}

/// AI administration: providers, flags, usage ledger.
fn require_integration_admin(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization()
        || ctx.has_capability(core_types::Capability::IntegrationsManage)
    {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Staff read visibility (admin surfaces of the flags map).
fn require_staff_read(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_manage_members() || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Staff AI authoring: ingest + quiz generation.
fn require_ai_staff(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.can_manage_organization() || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Learner surfaces: tutor + recommendations (students Learn, staff Teach).
fn require_ai_user(ctx: &RequestContext) -> Result<(), ApiError> {
    if ctx.has_capability(core_types::Capability::Learn) || ctx.can_teach() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

// ---------------------------------------------------------------------------
// Feature flags + role gating
// ---------------------------------------------------------------------------

const AI_FEATURES: &[&str] = &["tutor", "quizgen", "recommend", "feedback", "summary"];
const ROLE_NAMES: &[&str] = &[
    "org_owner",
    "org_admin",
    "teacher",
    "ta",
    "student",
    "parent",
];

/// Honor the tenant's `ai_feature_flags` row for `feature`: missing row means
/// enabled-for-all; an empty `roles` array means all roles. The caller's
/// `tenant_role` string must appear in `roles` otherwise.
async fn ensure_feature_enabled(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    feature: &str,
    ctx: &RequestContext,
) -> Result<(), ApiError> {
    let row: Option<(bool, Value)> = sqlx::query_as(
        "SELECT enabled, roles FROM ai_feature_flags WHERE tenant_id = $1 AND feature = $2",
    )
    .bind(tenant_id)
    .bind(feature)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;

    let Some((enabled, roles)) = row else {
        return Ok(());
    };
    if !enabled {
        return Err(ApiError::Forbidden);
    }
    let allowed: Vec<String> = roles
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if allowed.is_empty() {
        return Ok(());
    }
    let role = ctx
        .tenant_role
        .map(|r| r.as_str().to_string())
        .unwrap_or_default();
    if allowed.contains(&role) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

// ---------------------------------------------------------------------------
// LlmClient seam (MockLlm is the only impl in Phase A — deterministic, no
// network; select_client is the Phase B swap point)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct MockQuizItem {
    pub stem: String,
    pub options: Vec<String>,
    pub answer: usize,
    pub bloom: &'static str,
}

trait LlmClient: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn tutor_answer(&self, question: &str, contexts: &[String]) -> String;
    fn quiz_items(&self, topic: &str, num: usize, difficulty: &str) -> Vec<MockQuizItem>;
}

struct MockLlm;

impl LlmClient for MockLlm {
    fn provider_name(&self) -> &'static str {
        "mock"
    }

    fn tutor_answer(&self, question: &str, contexts: &[String]) -> String {
        if contexts.is_empty() {
            return format!(
                "[mock] No indexed course material matched \"{question}\" yet. \
                 Ask your teacher to ingest content for this course, or rephrase \
                 the question."
            );
        }
        let mut answer =
            format!("[mock] Here is what the indexed material says about \"{question}\":");
        for (i, chunk) in contexts.iter().enumerate().take(3) {
            answer.push_str(&format!("\n{}. {chunk}", i + 1));
        }
        answer
    }

    fn quiz_items(&self, topic: &str, num: usize, difficulty: &str) -> Vec<MockQuizItem> {
        const BLOOM: [&str; 4] = ["remember", "understand", "apply", "analyze"];
        (0..num)
            .map(|i| {
                let answer = i % 4;
                MockQuizItem {
                    stem: format!(
                        "(mock/{difficulty}) Which option best matches the concept \
                         '{topic}'? [item {}/{}]",
                        i + 1,
                        num
                    ),
                    options: (0..4)
                        .map(|o| {
                            if o == answer {
                                format!("Correct: {topic} (variant {o})")
                            } else {
                                format!("Distractor {o} for '{topic}'")
                            }
                        })
                        .collect(),
                    answer,
                    bloom: BLOOM[i % BLOOM.len()],
                }
            })
            .collect()
    }
}

fn select_client(_provider: Option<&AiProviderDto>) -> Box<dyn LlmClient> {
    // Phase B: when `_provider` is Some and a key can be resolved from its
    // `key_ref`, construct a real HTTP-backed client here (openai/azure/
    // ollama). Until then — and ALWAYS under test — the deterministic mock
    // answers without touching the network.
    Box::new(MockLlm)
}

fn approx_tokens(s: &str) -> i32 {
    (s.split_whitespace().count() as i32).max(1)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

// ---------------------------------------------------------------------------
// DTOs (local to this file)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiProviderDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub key_ref: Option<String>,
    pub active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiFeatureFlagDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub feature: String,
    pub enabled: bool,
    pub roles: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiChunkDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub course_id: Option<Uuid>,
    pub lesson_id: Option<Uuid>,
    pub chunk_text: String,
    pub source_uri: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiTutorSessionDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub course_id: Option<Uuid>,
    pub title: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiTutorMessageDto {
    pub id: Uuid,
    pub session_id: Uuid,
    pub role: String,
    pub content: String,
    pub citations: Value,
    pub tokens: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AiGenJobDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub kind: String,
    pub input: Value,
    pub status: String,
    pub output: Option<Value>,
    pub requested_by: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageRowDto {
    pub feature: String,
    pub day: chrono::NaiveDate,
    pub requests: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_micros: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct RetrievedChunk {
    id: Uuid,
    course_id: Option<Uuid>,
    lesson_id: Option<Uuid>,
    chunk_text: String,
    source_uri: Option<String>,
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

const PROVIDER_NAMES: &[&str] = &["openai", "azure", "ollama"];

fn req_provider_name(value: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if PROVIDER_NAMES.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(ApiError::Validation(format!(
            "invalid provider name '{v}' (expected one of {})",
            PROVIDER_NAMES.join("/")
        )))
    }
}

#[derive(Deserialize)]
pub struct CreateProvider {
    pub name: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub key_ref: Option<String>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Deserialize, Default)]
pub struct PatchProvider {
    pub name: Option<String>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub base_url: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub model: Option<Option<String>>,
    #[serde(default, with = "::serde_with::rust::double_option")]
    pub key_ref: Option<Option<String>>,
    pub active: Option<bool>,
}

#[derive(Deserialize)]
pub struct FlagUpsert {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub roles: Option<Vec<String>>,
}

fn default_true() -> bool {
    true
}

/// PUT /v1/ai/flags body: `{ "<feature>": {"enabled": bool, "roles": [..]} }`
#[derive(Deserialize)]
pub struct PutFlags {
    #[serde(flatten)]
    pub flags: HashMap<String, FlagUpsert>,
}

#[derive(Deserialize)]
pub struct IngestBody {
    pub course_id: Option<Uuid>,
    pub lesson_id: Option<Uuid>,
    pub text: String,
    pub source_uri: Option<String>,
}

#[derive(Serialize)]
pub struct IngestResult {
    pub count: usize,
    pub provider: &'static str,
    pub chunks: Vec<AiChunkDto>,
}

#[derive(Deserialize)]
pub struct CreateTutorSession {
    pub course_id: Option<Uuid>,
    pub title: Option<String>,
}

#[derive(Deserialize)]
pub struct AskBody {
    pub question: String,
}

#[derive(Serialize)]
pub struct AskResult {
    pub session_id: Uuid,
    pub provider: &'static str,
    pub answer: AiTutorMessageDto,
    pub citations: Value,
    pub used_chunks: usize,
}

#[derive(Deserialize)]
pub struct QuizGenBody {
    pub course_id: Option<Uuid>,
    pub topic: String,
    pub num: Option<i64>,
    pub difficulty: Option<String>,
}

#[derive(Serialize)]
pub struct QuizGenResult {
    pub job: AiGenJobDto,
    pub provider: &'static str,
    pub items: Vec<MockQuizItem>,
}

#[derive(Deserialize)]
pub struct RecommendQuery {
    pub course_id: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct RecommendationDto {
    pub course_id: Option<Uuid>,
    pub lesson_id: Option<Uuid>,
    pub source_uri: Option<String>,
    pub score: f64,
    pub overlap_tags: Vec<String>,
}

#[derive(Deserialize)]
pub struct UsageQuery {
    pub days: Option<i64>,
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/ai/providers",
            routing::post(create_provider).get(list_providers),
        )
        .route(
            "/v1/ai/providers/{id}",
            routing::patch(patch_provider).delete(delete_provider),
        )
        .route("/v1/ai/flags", routing::get(list_flags).put(put_flags))
        .route("/v1/ai/ingest", routing::post(ingest))
        .route(
            "/v1/ai/tutor/sessions",
            routing::post(create_tutor_session).get(list_tutor_sessions),
        )
        .route("/v1/ai/tutor/sessions/{id}/ask", routing::post(ask_tutor))
        .route("/v1/ai/quizgen", routing::post(quizgen))
        .route("/v1/ai/recommendations", routing::get(recommendations))
        .route("/v1/ai/usage", routing::get(usage))
}

// ---------------------------------------------------------------------------
// Providers (OrgManage / IntegrationsManage)
// ---------------------------------------------------------------------------

async fn create_provider(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateProvider>,
) -> Result<Json<AiProviderDto>, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = req_provider_name(&body.name)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, AiProviderDto>(
        "INSERT INTO ai_providers (tenant_id, name, base_url, model, key_ref, active)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, tenant_id, name, base_url, model, key_ref, active,
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(&name)
    .bind(
        body.base_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(
        body.model
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(
        body.key_ref
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(body.active)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_providers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<AiProviderDto>>, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, AiProviderDto>(
        "SELECT id, tenant_id, name, base_url, model, key_ref, active,
                created_at, updated_at
           FROM ai_providers WHERE tenant_id = $1
          ORDER BY name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tenant)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn fetch_provider(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<AiProviderDto>, ApiError> {
    sqlx::query_as::<_, AiProviderDto>(
        "SELECT id, tenant_id, name, base_url, model, key_ref, active,
                created_at, updated_at
           FROM ai_providers WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn patch_provider(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchProvider>,
) -> Result<Json<AiProviderDto>, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let name = body.name.as_deref().map(req_provider_name).transpose()?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let current = fetch_provider(&mut tx, tenant, id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let row = sqlx::query_as::<_, AiProviderDto>(
        "UPDATE ai_providers SET name = $1, base_url = $2, model = $3,
                key_ref = $4, active = $5, updated_at = now()
          WHERE id = $6 AND tenant_id = $7
         RETURNING id, tenant_id, name, base_url, model, key_ref, active,
                   created_at, updated_at",
    )
    .bind(name.unwrap_or(current.name))
    .bind(body.base_url.unwrap_or(current.base_url))
    .bind(body.model.unwrap_or(current.model))
    .bind(body.key_ref.unwrap_or(current.key_ref))
    .bind(body.active.unwrap_or(current.active))
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| integrity_err(e, false))?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn delete_provider(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let res = sqlx::query("DELETE FROM ai_providers WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(|e| integrity_err(e, true))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await.map_err(internal)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Feature flags (GET: staff; PUT: OrgManage / IntegrationsManage)
// ---------------------------------------------------------------------------

async fn list_flags(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<AiFeatureFlagDto>>, ApiError> {
    require_staff_read(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, AiFeatureFlagDto>(
        "SELECT id, tenant_id, feature, enabled, roles, created_at, updated_at
           FROM ai_feature_flags WHERE tenant_id = $1 ORDER BY feature ASC",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

async fn put_flags(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<PutFlags>,
) -> Result<Json<Vec<AiFeatureFlagDto>>, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;

    for (feature, upsert) in &body.flags {
        if !AI_FEATURES.contains(&feature.as_str()) {
            return Err(ApiError::Validation(format!(
                "unknown feature '{feature}' (expected one of {})",
                AI_FEATURES.join("/")
            )));
        }
        if let Some(roles) = &upsert.roles {
            for role in roles {
                if !ROLE_NAMES.contains(&role.as_str()) {
                    return Err(ApiError::Validation(format!("invalid role '{role}'")));
                }
            }
        }
    }

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    for (feature, upsert) in &body.flags {
        let roles = json!(upsert.roles.clone().unwrap_or_default());
        sqlx::query_as::<_, AiFeatureFlagDto>(
            "INSERT INTO ai_feature_flags (tenant_id, feature, enabled, roles)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (tenant_id, feature) DO UPDATE
                SET enabled = EXCLUDED.enabled, roles = EXCLUDED.roles,
                    updated_at = now()
             RETURNING id, tenant_id, feature, enabled, roles, created_at, updated_at",
        )
        .bind(tenant)
        .bind(feature)
        .bind(upsert.enabled)
        .bind(roles)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
    }
    let rows = sqlx::query_as::<_, AiFeatureFlagDto>(
        "SELECT id, tenant_id, feature, enabled, roles, created_at, updated_at
           FROM ai_feature_flags WHERE tenant_id = $1 ORDER BY feature ASC",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Ingest: naive 800-char chunking into ai_content_chunks
// ---------------------------------------------------------------------------

const CHUNK_SIZE: usize = 800;
const MAX_INGEST_CHARS: usize = 200_000;

fn split_chunks(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.trim().chars().collect();
    chars
        .chunks(CHUNK_SIZE)
        .map(|c| c.iter().collect::<String>().trim().to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

async fn ingest(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<IngestBody>,
) -> Result<Json<IngestResult>, ApiError> {
    require_ai_staff(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let text = req_text(&body.text, "text", MAX_INGEST_CHARS)?;
    let pieces = split_chunks(&text);
    if pieces.is_empty() {
        return Err(ApiError::Validation("text_required".into()));
    }
    let source_uri = body
        .source_uri
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let mut chunks = Vec::with_capacity(pieces.len());
    for piece in &pieces {
        let embedding = json!({"stub": true, "kind": "token-hash", "dims": 0});
        let row = sqlx::query_as::<_, AiChunkDto>(
            "INSERT INTO ai_content_chunks
                (tenant_id, course_id, lesson_id, chunk_text, embedding, source_uri)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, tenant_id, course_id, lesson_id, chunk_text,
                       source_uri, created_at",
        )
        .bind(tenant)
        .bind(body.course_id)
        .bind(body.lesson_id)
        .bind(piece)
        .bind(embedding)
        .bind(source_uri)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        chunks.push(row);
    }
    tx.commit().await.map_err(internal)?;
    let count = chunks.len();
    Ok(Json(IngestResult {
        count,
        provider: "mock",
        chunks,
    }))
}

// ---------------------------------------------------------------------------
// Tutor sessions (Learn or Teach)
// ---------------------------------------------------------------------------

async fn create_tutor_session(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<CreateTutorSession>,
) -> Result<Json<AiTutorSessionDto>, ApiError> {
    require_ai_user(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let title = body
        .title
        .as_deref()
        .map(|v| req_text(v, "title", 200))
        .transpose()?
        .unwrap_or_else(|| "New tutor session".to_string());

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let row = sqlx::query_as::<_, AiTutorSessionDto>(
        "INSERT INTO ai_tutor_sessions (tenant_id, user_id, course_id, title)
         VALUES ($1, $2, $3, $4)
         RETURNING id, tenant_id, user_id, course_id, title, created_at",
    )
    .bind(tenant)
    .bind(ctx.user_id)
    .bind(body.course_id)
    .bind(&title)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}

async fn list_tutor_sessions(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<Pagination>,
) -> Result<Json<Vec<AiTutorSessionDto>>, ApiError> {
    require_ai_user(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let (limit, offset) = page(&q);
    let staff = ctx.can_teach() || ctx.can_manage_organization();

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = if staff {
        sqlx::query_as::<_, AiTutorSessionDto>(
            "SELECT id, tenant_id, user_id, course_id, title, created_at
               FROM ai_tutor_sessions WHERE tenant_id = $1
              ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(tenant)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        sqlx::query_as::<_, AiTutorSessionDto>(
            "SELECT id, tenant_id, user_id, course_id, title, created_at
               FROM ai_tutor_sessions WHERE tenant_id = $1 AND user_id = $2
              ORDER BY created_at DESC LIMIT $3 OFFSET $4",
        )
        .bind(tenant)
        .bind(ctx.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

/// Tokenize a question into lowercase alphanumeric terms (max `max` terms,
/// each at least 3 chars) for ILIKE retrieval.
fn query_tokens(question: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for term in question.split(|c: char| !c.is_alphanumeric()) {
        let t = term.trim().to_lowercase();
        if t.chars().count() >= 3 && !out.contains(&t) {
            out.push(t);
            if out.len() >= max {
                break;
            }
        }
    }
    out
}

/// Escape a term for a LIKE/ILIKE pattern literal.
fn like_pattern(term: &str) -> String {
    let mut pattern = String::from("%");
    for ch in term.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

/// POST /v1/ai/tutor/sessions/{id}/ask — retrieve top-3 in-tenant chunks via
/// ILIKE term overlap, answer through the LlmClient seam (mock in Phase A),
/// persist the user + assistant messages with citations and meter usage.
async fn ask_tutor(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<AskBody>,
) -> Result<Json<AskResult>, ApiError> {
    require_ai_user(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let question = req_text(&body.question, "question", 2000)?;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;

    let session = sqlx::query_as::<_, AiTutorSessionDto>(
        "SELECT id, tenant_id, user_id, course_id, title, created_at
           FROM ai_tutor_sessions WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or(ApiError::NotFound)?;
    let staff = ctx.can_teach() || ctx.can_manage_organization();
    if !staff && session.user_id != ctx.user_id {
        return Err(ApiError::Forbidden);
    }

    ensure_feature_enabled(&mut tx, tenant, "tutor", &ctx).await?;

    // Retrieval: ILIKE top-3 chunks in-tenant (naive keyword OR-match).
    let tokens = query_tokens(&question, 6);
    let chunks: Vec<RetrievedChunk> = if tokens.is_empty() {
        sqlx::query_as::<_, RetrievedChunk>(
            "SELECT id, course_id, lesson_id, chunk_text, source_uri
               FROM ai_content_chunks WHERE tenant_id = $1
              ORDER BY created_at DESC LIMIT 3",
        )
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        let mut ors = String::new();
        for i in 0..tokens.len() {
            if !ors.is_empty() {
                ors.push_str(" OR ");
            }
            ors.push_str(&format!("chunk_text ILIKE ${}", i + 2));
        }
        // Term count is bounded above and table/column names are fixed — the
        // dynamic fragment only interpolates parameter placeholders.
        let sql = format!(
            "SELECT id, course_id, lesson_id, chunk_text, source_uri
               FROM ai_content_chunks WHERE tenant_id = $1 AND ({ors})
              ORDER BY created_at DESC LIMIT 3"
        );
        let mut q = sqlx::query_as::<_, RetrievedChunk>(sqlx::AssertSqlSafe(sql)).bind(tenant);
        for term in &tokens {
            q = q.bind(like_pattern(term));
        }
        q.fetch_all(&mut *tx).await.map_err(internal)?
    };

    let provider: Option<AiProviderDto> = sqlx::query_as::<_, AiProviderDto>(
        "SELECT id, tenant_id, name, base_url, model, key_ref, active,
                created_at, updated_at
           FROM ai_providers WHERE tenant_id = $1 AND active = TRUE
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let client = select_client(provider.as_ref());

    let contexts: Vec<String> = chunks
        .iter()
        .map(|c| truncate_chars(&c.chunk_text, 400))
        .collect();
    let answer_text = client.tutor_answer(&question, &contexts);
    let provider_name = client.provider_name();
    let citations = Value::Array(
        chunks
            .iter()
            .map(|c| {
                json!({
                    "chunk_id": c.id,
                    "course_id": c.course_id,
                    "lesson_id": c.lesson_id,
                    "source_uri": c.source_uri,
                    "snippet": truncate_chars(&c.chunk_text, 160),
                })
            })
            .collect(),
    );

    let tokens_in = approx_tokens(&question)
        + chunks
            .iter()
            .map(|c| approx_tokens(&c.chunk_text))
            .sum::<i32>();
    let tokens_out = approx_tokens(&answer_text);

    sqlx::query_as::<_, AiTutorMessageDto>(
        "INSERT INTO ai_tutor_messages (tenant_id, session_id, role, content, citations, tokens)
         VALUES ($1, $2, 'user', $3, '[]'::jsonb, $4)
         RETURNING id, session_id, role, content, citations, tokens, created_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(&question)
    .bind(approx_tokens(&question))
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let answer = sqlx::query_as::<_, AiTutorMessageDto>(
        "INSERT INTO ai_tutor_messages (tenant_id, session_id, role, content, citations, tokens)
         VALUES ($1, $2, 'assistant', $3, $4, $5)
         RETURNING id, session_id, role, content, citations, tokens, created_at",
    )
    .bind(tenant)
    .bind(id)
    .bind(&answer_text)
    .bind(&citations)
    .bind(tokens_out)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    sqlx::query(
        "INSERT INTO ai_usage_ledger (tenant_id, feature, tokens_in, tokens_out, cost_micros)
         VALUES ($1, 'tutor', $2, $3, 0)",
    )
    .bind(tenant)
    .bind(i64::from(tokens_in))
    .bind(i64::from(tokens_out))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;
    let used_chunks = chunks.len();
    Ok(Json(AskResult {
        session_id: id,
        provider: provider_name,
        answer,
        citations,
        used_chunks,
    }))
}

// ---------------------------------------------------------------------------
// Quiz generation (staff; deterministic mock items + done gen job)
// MVP intentionally does NOT write into the quizzes tables (FK coupling is
// Phase B) — items are returned alongside the job id only.
// ---------------------------------------------------------------------------

async fn quizgen(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(body): Json<QuizGenBody>,
) -> Result<Json<QuizGenResult>, ApiError> {
    require_ai_staff(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let topic = req_text(&body.topic, "topic", 200)?;
    let num = body.num.unwrap_or(5).clamp(1, 10) as usize;
    let difficulty = match body
        .difficulty
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None => "medium".to_string(),
        Some(d) if matches!(d, "easy" | "medium" | "hard") => d.to_string(),
        Some(d) => return Err(ApiError::Validation(format!("invalid difficulty '{d}'"))),
    };

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    ensure_feature_enabled(&mut tx, tenant, "quizgen", &ctx).await?;

    let provider: Option<AiProviderDto> = sqlx::query_as::<_, AiProviderDto>(
        "SELECT id, tenant_id, name, base_url, model, key_ref, active,
                created_at, updated_at
           FROM ai_providers WHERE tenant_id = $1 AND active = TRUE
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let client = select_client(provider.as_ref());
    let items = client.quiz_items(&topic, num, &difficulty);
    let provider_name = client.provider_name();

    let input = json!({
        "course_id": body.course_id,
        "topic": topic,
        "num": num,
        "difficulty": difficulty,
    });
    let output = serde_json::to_value(&items).unwrap_or(Value::Null);

    let job = sqlx::query_as::<_, AiGenJobDto>(
        "INSERT INTO ai_gen_jobs (tenant_id, kind, input, status, output, requested_by)
         VALUES ($1, 'quizgen', $2, 'done', $3, $4)
         RETURNING id, tenant_id, kind, input, status, output, requested_by,
                   created_at, updated_at",
    )
    .bind(tenant)
    .bind(&input)
    .bind(&output)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let tokens_out = approx_tokens(&output.to_string());
    sqlx::query(
        "INSERT INTO ai_usage_ledger (tenant_id, feature, tokens_in, tokens_out, cost_micros)
         VALUES ($1, 'quizgen', $2, $3, 0)",
    )
    .bind(tenant)
    .bind(i64::from(approx_tokens(&topic)))
    .bind(i64::from(tokens_out))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;
    Ok(Json(QuizGenResult {
        job,
        provider: provider_name,
        items,
    }))
}

// ---------------------------------------------------------------------------
// Recommendations (Learn or Teach): token-set ("tag") overlap + embedding-
// stub Jaccard between each lesson-unit and the rest of the corpus.
// ---------------------------------------------------------------------------

fn tokenize(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 3)
        .map(str::to_string)
        .collect()
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct UnitKey {
    course_id: Option<Uuid>,
    lesson_id: Option<Uuid>,
    source_uri: Option<String>,
}

/// Score every lesson-unit against the union of all the OTHER units, and
/// return the tokens it shares with them (at most 5, sorted).
///
/// That union plus the unit itself is exactly the corpus, so
/// `jaccard(unit, rest)` collapses to `shared / corpus`, where `shared` counts
/// the unit's tokens that occur in at least one other unit. A single document
/// frequency pass therefore yields both the score and the overlap tags without
/// materialising a comparison set per unit.
fn score_units(units: BTreeMap<UnitKey, HashSet<String>>) -> Vec<(UnitKey, f64, Vec<String>)> {
    let mut doc_freq: HashMap<String, usize> = HashMap::new();
    for tokens in units.values() {
        for token in tokens {
            *doc_freq.entry(token.clone()).or_insert(0) += 1;
        }
    }
    let corpus = doc_freq.len() as f64;
    units
        .into_iter()
        .map(|(key, tokens)| {
            let mut shared: Vec<String> = tokens
                .into_iter()
                .filter(|t| doc_freq.get(t).is_some_and(|n| *n > 1))
                .collect();
            shared.sort();
            let score = if corpus > 0.0 {
                shared.len() as f64 / corpus
            } else {
                0.0
            };
            shared.truncate(5);
            (key, score, shared)
        })
        .collect()
}

async fn recommendations(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<RecommendQuery>,
) -> Result<Json<Vec<RecommendationDto>>, ApiError> {
    require_ai_user(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let limit = q.limit.unwrap_or(5).clamp(1, 20) as usize;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    ensure_feature_enabled(&mut tx, tenant, "recommend", &ctx).await?;

    let rows: Vec<RetrievedChunk> = if let Some(course_id) = q.course_id {
        sqlx::query_as::<_, RetrievedChunk>(
            "SELECT id, course_id, lesson_id, chunk_text, source_uri
               FROM ai_content_chunks WHERE tenant_id = $1 AND course_id = $2
              ORDER BY created_at ASC LIMIT 1000",
        )
        .bind(tenant)
        .bind(course_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    } else {
        sqlx::query_as::<_, RetrievedChunk>(
            "SELECT id, course_id, lesson_id, chunk_text, source_uri
               FROM ai_content_chunks WHERE tenant_id = $1
              ORDER BY created_at ASC LIMIT 1000",
        )
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?
    };
    tx.commit().await.map_err(internal)?;

    if rows.is_empty() {
        return Ok(Json(Vec::new()));
    }

    // Group chunks into lesson-units; BTreeMap keeps ordering deterministic.
    let mut units: BTreeMap<UnitKey, HashSet<String>> = BTreeMap::new();
    for chunk in &rows {
        let key = UnitKey {
            course_id: chunk.course_id,
            lesson_id: chunk.lesson_id,
            source_uri: chunk.source_uri.clone(),
        };
        units
            .entry(key)
            .or_default()
            .extend(tokenize(&chunk.chunk_text));
    }

    let mut recs: Vec<RecommendationDto> = score_units(units)
        .into_iter()
        .map(|(key, score, overlap_tags)| RecommendationDto {
            course_id: key.course_id,
            lesson_id: key.lesson_id,
            source_uri: key.source_uri,
            score,
            overlap_tags,
        })
        .collect();
    recs.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    recs.truncate(limit);
    Ok(Json(recs))
}

// ---------------------------------------------------------------------------
// Usage (OrgManage / IntegrationsManage): totals by feature/day
// ---------------------------------------------------------------------------

async fn usage(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<UsageQuery>,
) -> Result<Json<Vec<UsageRowDto>>, ApiError> {
    require_integration_admin(&ctx)?;
    let tenant = active_tenant(&ctx)?;
    let days = q.days.unwrap_or(30).clamp(1, 90) as i32;

    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(internal)?;
    let rows = sqlx::query_as::<_, UsageRowDto>(
        "SELECT feature,
                date_trunc('day', created_at)::date AS day,
                COUNT(*) AS requests,
                COALESCE(SUM(tokens_in), 0) AS tokens_in,
                COALESCE(SUM(tokens_out), 0) AS tokens_out,
                COALESCE(SUM(cost_micros), 0) AS cost_micros
           FROM ai_usage_ledger
          WHERE tenant_id = $1 AND created_at >= now() - make_interval(days => $2)
          GROUP BY feature, day
          ORDER BY day DESC, feature ASC",
    )
    .bind(tenant)
    .bind(days)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(tokens: &[&str]) -> HashSet<String> {
        tokens.iter().map(|t| (*t).to_string()).collect()
    }

    fn unit_key(n: u8) -> UnitKey {
        UnitKey {
            course_id: None,
            lesson_id: None,
            source_uri: Some(format!("unit-{n}")),
        }
    }

    #[test]
    fn score_units_counts_tokens_shared_with_other_units() {
        let mut units = BTreeMap::new();
        units.insert(unit_key(1), unit(&["alpha", "beta", "gamma"]));
        units.insert(unit_key(2), unit(&["beta", "delta"]));

        let scored = score_units(units);

        // Corpus holds 4 distinct tokens and only "beta" occurs in both units,
        // so each unit scores 1/4 and reports "beta" as its overlap tag.
        assert_eq!(scored.len(), 2);
        for (_, score, tags) in &scored {
            assert_eq!(tags.len(), 1);
            assert_eq!(tags[0], "beta");
            assert!((score - 0.25).abs() < 1e-9, "unexpected score {score}");
        }
    }

    #[test]
    fn score_units_scores_a_lone_unit_zero() {
        let mut units = BTreeMap::new();
        units.insert(unit_key(1), unit(&["alpha", "beta"]));

        let scored = score_units(units);

        assert_eq!(scored.len(), 1);
        assert!(scored[0].1.abs() < 1e-9);
        assert!(scored[0].2.is_empty());
    }

    #[test]
    fn score_units_caps_overlap_tags_at_five() {
        let shared = ["aaa", "bbb", "ccc", "ddd", "eee", "fff", "ggg"];
        let mut units = BTreeMap::new();
        units.insert(unit_key(1), unit(&shared));
        units.insert(unit_key(2), unit(&shared));

        let scored = score_units(units);

        for (_, score, tags) in &scored {
            assert_eq!(tags.len(), 5);
            assert_eq!(tags[0], "aaa");
            // Every token is shared, so the score is a perfect 1.0.
            assert!((score - 1.0).abs() < 1e-9, "unexpected score {score}");
        }
    }
}
