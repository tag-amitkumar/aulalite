-- migrations/20260912000003_live_nl_offline.sql
-- Phase C: Live AI + NL queries + offline sync.
--
--   * live_transcripts   — per-session speech transcript segments (Teach
--     upserts; deterministic extractive summarizer reads them).
--   * live_summaries     — deterministic extractive summary per session:
--     first-sentences summary, keyword chapters, action lines, study guide.
--   * nl_queries         — audit log of every natural-language question and
--     the fixed parameterized aggregate SQL it routed to (never raw SQL from
--     the client).
--   * offline_outbox     — device push queue (quiz_attempt / progress / note)
--     with idempotency by (tenant, user, device, payload hash) and
--     queued -> applied | conflict status, applied FIFO last-write-wins.
--   * offline_snapshots  — per (tenant, user, course) offline bundle stub with
--     a monotonically bumping version.
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP foundation /
-- learning AI migrations (`tenant_id =
-- current_setting('app.tenant_id', true)::uuid`), so the non-bypass
-- `aulalite_app` role only ever sees its own tenant's rows.
--
-- Cross-table notes:
--   * `session_id` on live_transcripts/live_summaries and `course_id` on
--     offline_snapshots are FK-LESS UUIDs: transcripts/summaries must survive
--     live-session purges and offline bundles must survive course deletion
--     (same precedent as Phase B's FK-less artifact ids).
--   * `nl_queries.user_id` and `offline_*.user_id` REFERENCES users(id)
--     ON DELETE CASCADE: these are per-user activity logs/queues and are
--     meaningless once the user (and their erasure request) is gone.
--   * `offline_outbox.payload_hash` (sha256 hex of the canonical payload)
--     backs push idempotency: re-pushing the identical payload on the same
--     device is a no-op instead of a duplicate queued op.

-- ============================================================================
-- live_transcripts — transcript segments per live session, unique per
-- (tenant, session); handlers upsert the whole segment list
-- ============================================================================

CREATE TABLE live_transcripts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    session_id UUID NOT NULL,
    lang TEXT NOT NULL DEFAULT 'en'
        CHECK (char_length(lang) BETWEEN 1 AND 16),
    segments JSONB NOT NULL DEFAULT '[]'::jsonb,
    full_text TEXT NOT NULL DEFAULT ''
        CHECK (char_length(full_text) <= 200000),
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, session_id)
);

CREATE INDEX live_transcripts_tenant_idx ON live_transcripts (tenant_id);
CREATE INDEX live_transcripts_session_idx ON live_transcripts (session_id);
CREATE INDEX live_transcripts_tenant_created_idx
    ON live_transcripts (tenant_id, created_at DESC);

ALTER TABLE live_transcripts ENABLE ROW LEVEL SECURITY;
ALTER TABLE live_transcripts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON live_transcripts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON live_transcripts TO aulalite_app;

-- ============================================================================
-- live_summaries — deterministic extractive summary, one per
-- (tenant, session); status 'pending' until the summarizer stores 'ready'
-- ============================================================================

CREATE TABLE live_summaries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    session_id UUID NOT NULL,
    summary TEXT NOT NULL DEFAULT ''
        CHECK (char_length(summary) <= 8000),
    chapters JSONB NOT NULL DEFAULT '[]'::jsonb,
    actions JSONB NOT NULL DEFAULT '[]'::jsonb,
    study_guide TEXT NOT NULL DEFAULT ''
        CHECK (char_length(study_guide) <= 8000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'ready')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, session_id)
);

CREATE INDEX live_summaries_tenant_idx ON live_summaries (tenant_id);
CREATE INDEX live_summaries_session_idx ON live_summaries (session_id);

ALTER TABLE live_summaries ENABLE ROW LEVEL SECURITY;
ALTER TABLE live_summaries FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON live_summaries
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON live_summaries TO aulalite_app;

-- ============================================================================
-- nl_queries — audit log: question, the allow-listed parameterized SQL it
-- routed to, and the returned aggregate rows/chart. Never client SQL.
-- ============================================================================

CREATE TABLE nl_queries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    question TEXT NOT NULL
        CHECK (char_length(question) BETWEEN 1 AND 1000),
    intent TEXT NOT NULL DEFAULT 'unsupported'
        CHECK (intent IN ('fee_defaulters', 'attendance', 'at_risk',
                          'enrolment', 'unsupported')),
    sql_text TEXT NOT NULL DEFAULT ''
        CHECK (char_length(sql_text) <= 4000),
    rows JSONB NOT NULL DEFAULT '[]'::jsonb,
    chart JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX nl_queries_tenant_idx ON nl_queries (tenant_id);
CREATE INDEX nl_queries_tenant_user_idx
    ON nl_queries (tenant_id, user_id, created_at DESC);

ALTER TABLE nl_queries ENABLE ROW LEVEL SECURITY;
ALTER TABLE nl_queries FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON nl_queries
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON nl_queries TO aulalite_app;

-- ============================================================================
-- offline_outbox — device op queue. Idempotent per
-- (tenant, user, device_id, payload_hash): re-pushing the same payload from
-- the same device is a no-op. Sync applies queued ops FIFO; base_version
-- below the highest applied version for the same entity key resolves to
-- 'conflict' (last-write-wins otherwise).
-- ============================================================================

CREATE TABLE offline_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id TEXT NOT NULL
        CHECK (char_length(device_id) BETWEEN 1 AND 128),
    op_kind TEXT NOT NULL
        CHECK (op_kind IN ('quiz_attempt', 'progress', 'note')),
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    payload_hash TEXT NOT NULL
        CHECK (char_length(payload_hash) = 64),
    base_version INTEGER NOT NULL DEFAULT 0 CHECK (base_version >= 0),
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'applied', 'conflict')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    applied_at TIMESTAMPTZ,
    UNIQUE (tenant_id, user_id, device_id, payload_hash)
);

CREATE INDEX offline_outbox_tenant_idx ON offline_outbox (tenant_id);
CREATE INDEX offline_outbox_sync_idx
    ON offline_outbox (tenant_id, user_id, status, created_at);

ALTER TABLE offline_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE offline_outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON offline_outbox
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON offline_outbox TO aulalite_app;

-- ============================================================================
-- offline_snapshots — offline bundle stub per (tenant, user, course); each
-- snapshot fetch bumps `version` so devices can detect fresher bundles.
-- ============================================================================

CREATE TABLE offline_snapshots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    course_id UUID NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    bundle JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id, course_id)
);

CREATE INDEX offline_snapshots_tenant_idx ON offline_snapshots (tenant_id);
CREATE INDEX offline_snapshots_course_idx ON offline_snapshots (course_id);

ALTER TABLE offline_snapshots ENABLE ROW LEVEL SECURITY;
ALTER TABLE offline_snapshots FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON offline_snapshots
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON offline_snapshots TO aulalite_app;
