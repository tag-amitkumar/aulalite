-- migrations/20260912000001_ai_gateway.sql
-- Phase A: AI gateway — providers, feature flags, RAG content chunks,
-- tutor sessions/messages, generation jobs and the usage ledger.
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP migrations
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
--
-- Forward-only: policy creation is guarded (DROP POLICY IF EXISTS) so reruns
-- are safe; table/index creation relies on the migration ledger like every
-- other migration in this repo.
--
-- FK notes:
--   * ai_content_chunks.course_id / lesson_id are FK-LESS uuids: course and
--     lesson content may live in other stores/phases and chunks must survive
--     upstream deletes.
--   * ai_tutor_sessions.course_id is likewise FK-less (nullable).
--   * Human references (ai_tutor_sessions.user_id,
--     ai_gen_jobs.requested_by) REFERENCES users(id).
--   * ai_providers.key_ref holds a REFERENCE into the encrypted secret store
--     (see api_keys pattern) — the raw provider key never lives in this table.

-- ============================================================================
-- ai_providers — LLM provider config per tenant (one per kind, at most active)
-- ============================================================================

CREATE TABLE ai_providers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    name TEXT NOT NULL CHECK (name IN ('openai', 'azure', 'ollama')),
    base_url TEXT,
    model TEXT,
    key_ref TEXT,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX ai_providers_tenant_idx ON ai_providers (tenant_id);
CREATE INDEX ai_providers_tenant_active_idx ON ai_providers (tenant_id, active);

ALTER TABLE ai_providers ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_providers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_providers;
CREATE POLICY tenant_isolation ON ai_providers
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_providers TO aulalite_app;

-- ============================================================================
-- ai_feature_flags — per-feature on/off switch + allowed tenant roles
-- (roles jsonb: array of TenantRole strings; empty array => all roles)
-- ============================================================================

CREATE TABLE ai_feature_flags (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    feature TEXT NOT NULL
        CHECK (feature IN ('tutor', 'quizgen', 'recommend', 'feedback', 'summary')),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    roles JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, feature)
);

CREATE INDEX ai_feature_flags_tenant_idx ON ai_feature_flags (tenant_id);

ALTER TABLE ai_feature_flags ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_feature_flags FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_feature_flags;
CREATE POLICY tenant_isolation ON ai_feature_flags
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_feature_flags TO aulalite_app;

-- ============================================================================
-- ai_content_chunks — naive 800-char text chunks for retrieval (RAG-lite).
-- embedding is a JSONB STUB until the pgvector phase; Jaccard on tokens is
-- the MVP similarity.
-- ============================================================================

CREATE TABLE ai_content_chunks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    course_id UUID,
    lesson_id UUID,
    chunk_text TEXT NOT NULL CHECK (char_length(chunk_text) BETWEEN 1 AND 4000),
    embedding JSONB NOT NULL DEFAULT '{}'::jsonb,
    source_uri TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ai_content_chunks_tenant_idx ON ai_content_chunks (tenant_id);
CREATE INDEX ai_content_chunks_tenant_course_idx ON ai_content_chunks (tenant_id, course_id);
CREATE INDEX ai_content_chunks_tenant_lesson_idx ON ai_content_chunks (tenant_id, lesson_id);

ALTER TABLE ai_content_chunks ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_content_chunks FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_content_chunks;
CREATE POLICY tenant_isolation ON ai_content_chunks
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_content_chunks TO aulalite_app;

-- ============================================================================
-- ai_tutor_sessions — one Q&A conversation per user (optionally per course)
-- ============================================================================

CREATE TABLE ai_tutor_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    course_id UUID,
    title TEXT NOT NULL DEFAULT 'New tutor session'
        CHECK (char_length(title) BETWEEN 1 AND 200),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ai_tutor_sessions_tenant_idx ON ai_tutor_sessions (tenant_id);
CREATE INDEX ai_tutor_sessions_tenant_user_idx
    ON ai_tutor_sessions (tenant_id, user_id, created_at DESC);
CREATE INDEX ai_tutor_sessions_tenant_course_idx ON ai_tutor_sessions (tenant_id, course_id);

ALTER TABLE ai_tutor_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_tutor_sessions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_tutor_sessions;
CREATE POLICY tenant_isolation ON ai_tutor_sessions
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_tutor_sessions TO aulalite_app;

-- ============================================================================
-- ai_tutor_messages — append-only transcript; sessions cascade on delete
-- ============================================================================

CREATE TABLE ai_tutor_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    session_id UUID NOT NULL REFERENCES ai_tutor_sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system')),
    content TEXT NOT NULL CHECK (char_length(content) BETWEEN 1 AND 16000),
    citations JSONB NOT NULL DEFAULT '[]'::jsonb,
    tokens INTEGER NOT NULL DEFAULT 0 CHECK (tokens >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ai_tutor_messages_tenant_idx ON ai_tutor_messages (tenant_id);
CREATE INDEX ai_tutor_messages_session_idx
    ON ai_tutor_messages (session_id, created_at);

ALTER TABLE ai_tutor_messages ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_tutor_messages FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_tutor_messages;
CREATE POLICY tenant_isolation ON ai_tutor_messages
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_tutor_messages TO aulalite_app;

-- ============================================================================
-- ai_gen_jobs — async generation work log (MVP writes terminal 'done' rows
-- synchronously; 'pending/running/failed' exist for the Phase B worker)
-- ============================================================================

CREATE TABLE ai_gen_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    kind TEXT NOT NULL CHECK (kind IN ('quizgen', 'summary', 'feedback', 'recommend')),
    input JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'running', 'done', 'failed')),
    output JSONB,
    requested_by UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ai_gen_jobs_tenant_idx ON ai_gen_jobs (tenant_id);
CREATE INDEX ai_gen_jobs_tenant_status_idx ON ai_gen_jobs (tenant_id, status);
CREATE INDEX ai_gen_jobs_tenant_kind_idx ON ai_gen_jobs (tenant_id, kind, created_at DESC);
CREATE INDEX ai_gen_jobs_tenant_requester_idx ON ai_gen_jobs (tenant_id, requested_by);

ALTER TABLE ai_gen_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_gen_jobs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_gen_jobs;
CREATE POLICY tenant_isolation ON ai_gen_jobs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_gen_jobs TO aulalite_app;

-- ============================================================================
-- ai_usage_ledger — append-only metering (feature, tokens, cost in micros)
-- ============================================================================

CREATE TABLE ai_usage_ledger (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    feature TEXT NOT NULL CHECK (char_length(feature) BETWEEN 1 AND 64),
    tokens_in BIGINT NOT NULL DEFAULT 0 CHECK (tokens_in >= 0),
    tokens_out BIGINT NOT NULL DEFAULT 0 CHECK (tokens_out >= 0),
    cost_micros BIGINT NOT NULL DEFAULT 0 CHECK (cost_micros >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ai_usage_ledger_tenant_idx ON ai_usage_ledger (tenant_id);
CREATE INDEX ai_usage_ledger_tenant_feature_day_idx
    ON ai_usage_ledger (tenant_id, feature, created_at);

ALTER TABLE ai_usage_ledger ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_usage_ledger FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON ai_usage_ledger;
CREATE POLICY tenant_isolation ON ai_usage_ledger
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_usage_ledger TO aulalite_app;
