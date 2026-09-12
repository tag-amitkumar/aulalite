-- migrations/20260912000002_learning_ai.sql
-- Phase B: Learning AI. AI-assisted rubric feedback drafts, adaptive learning
-- paths, at-risk signals, a skill taxonomy with content tagging, micro flash
-- cards with SM-2 spaced repetition, XP events + leaderboard, accessibility
-- alternates and a translation cache.
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP foundation
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
--
-- Cross-table notes:
--   * `rubric_feedback_drafts.submission_id` is a FK-LESS UUID: drafts are
--     review artifacts and must survive submission purges/erasure flows.
--   * `at_risk_signals.student_profile_id` is likewise FK-LESS: signals are a
--     computed snapshot, not a live reference (same precedent as engage
--     phase `related_id`).
--   * `adaptive_paths.course_id`, `content_skill_tags.course_id/lesson_id`,
--     `micro_cards.course_id/lesson_id` and `a11y_alts.file_asset_id` are
--     FK-less UUIDs: content may be deleted/recreated while paths, tag
--     assignments, cards and accessibility text persist (media_key is an
--     object-storage key, not an asset row).
--   * `xp_events` already exists (gamification, 20260610000034) with kind/
--     points/created_at — this migration only ADDs the `meta` jsonb column it
--     was missing; no new table is created (creating one would collide).
--   * `srs_schedules.card_id` REFERENCES micro_cards(id) ON DELETE CASCADE:
--     review state is meaningless without its card.

-- ============================================================================
-- rubric_feedback_drafts — AI-generated feedback drafts (stub determinism in
-- the handler) with teacher approval workflow draft -> approved -> sent
-- ============================================================================

CREATE TABLE rubric_feedback_drafts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    submission_id UUID NOT NULL,
    rubric JSONB NOT NULL DEFAULT '{}'::jsonb,
    ai_summary TEXT NOT NULL DEFAULT ''
        CHECK (char_length(ai_summary) <= 4000),
    strengths JSONB NOT NULL DEFAULT '[]'::jsonb,
    gaps JSONB NOT NULL DEFAULT '[]'::jsonb,
    next JSONB NOT NULL DEFAULT '[]'::jsonb,
    confidence NUMERIC(5,2) NOT NULL DEFAULT 0
        CHECK (confidence >= 0 AND confidence <= 100),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'approved', 'sent')),
    teacher_override BOOLEAN NOT NULL DEFAULT FALSE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, submission_id)
);

CREATE INDEX rubric_feedback_drafts_tenant_idx ON rubric_feedback_drafts (tenant_id);
CREATE INDEX rubric_feedback_drafts_tenant_status_idx
    ON rubric_feedback_drafts (tenant_id, status);
CREATE INDEX rubric_feedback_drafts_submission_idx
    ON rubric_feedback_drafts (submission_id);

ALTER TABLE rubric_feedback_drafts ENABLE ROW LEVEL SECURITY;
ALTER TABLE rubric_feedback_drafts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON rubric_feedback_drafts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON rubric_feedback_drafts TO aulalite_app;

-- ============================================================================
-- adaptive_paths — one rule-engine path per (student, course)
-- ============================================================================

CREATE TABLE adaptive_paths (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    student_user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    course_id UUID NOT NULL,
    current_step INTEGER NOT NULL DEFAULT 0 CHECK (current_step >= 0),
    path JSONB NOT NULL DEFAULT '[]'::jsonb,
    mastery JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, student_user_id, course_id)
);

CREATE INDEX adaptive_paths_tenant_idx ON adaptive_paths (tenant_id);
CREATE INDEX adaptive_paths_tenant_student_idx
    ON adaptive_paths (tenant_id, student_user_id);
CREATE INDEX adaptive_paths_student_idx ON adaptive_paths (student_user_id);

ALTER TABLE adaptive_paths ENABLE ROW LEVEL SECURITY;
ALTER TABLE adaptive_paths FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON adaptive_paths
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON adaptive_paths TO aulalite_app;

-- ============================================================================
-- at_risk_signals — computed dropout-risk snapshot, one per student profile
-- ============================================================================

CREATE TABLE at_risk_signals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    student_profile_id UUID NOT NULL,
    score NUMERIC(5,2) NOT NULL DEFAULT 0
        CHECK (score >= 0 AND score <= 100),
    reasons JSONB NOT NULL DEFAULT '[]'::jsonb,
    level TEXT NOT NULL DEFAULT 'none'
        CHECK (level IN ('none', 'watch', 'support', 'urgent')),
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, student_profile_id)
);

CREATE INDEX at_risk_signals_tenant_idx ON at_risk_signals (tenant_id);
CREATE INDEX at_risk_signals_tenant_level_score_idx
    ON at_risk_signals (tenant_id, level, score DESC);
CREATE INDEX at_risk_signals_profile_idx ON at_risk_signals (student_profile_id);

ALTER TABLE at_risk_signals ENABLE ROW LEVEL SECURITY;
ALTER TABLE at_risk_signals FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON at_risk_signals
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON at_risk_signals TO aulalite_app;

-- ============================================================================
-- skill_taxonomy — tenant skill catalog (code unique per tenant)
-- ============================================================================

CREATE TABLE skill_taxonomy (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    code TEXT NOT NULL
        CHECK (char_length(code) BETWEEN 1 AND 64),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    level INTEGER NOT NULL DEFAULT 1 CHECK (level BETWEEN 1 AND 10),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, code)
);

CREATE INDEX skill_taxonomy_tenant_idx ON skill_taxonomy (tenant_id);

ALTER TABLE skill_taxonomy ENABLE ROW LEVEL SECURITY;
ALTER TABLE skill_taxonomy FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON skill_taxonomy
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON skill_taxonomy TO aulalite_app;

-- ============================================================================
-- content_skill_tags — keyword-tagger output mapping content to skills
-- ============================================================================

CREATE TABLE content_skill_tags (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    course_id UUID NOT NULL,
    lesson_id UUID NOT NULL,
    skill_code TEXT NOT NULL,
    weight NUMERIC(6,2) NOT NULL DEFAULT 1.0 CHECK (weight > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, course_id, lesson_id, skill_code)
);

CREATE INDEX content_skill_tags_tenant_idx ON content_skill_tags (tenant_id);
CREATE INDEX content_skill_tags_content_idx
    ON content_skill_tags (tenant_id, course_id, lesson_id);
CREATE INDEX content_skill_tags_skill_idx ON content_skill_tags (skill_code);

ALTER TABLE content_skill_tags ENABLE ROW LEVEL SECURITY;
ALTER TABLE content_skill_tags FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON content_skill_tags
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON content_skill_tags TO aulalite_app;

-- ============================================================================
-- micro_cards — atomic front/back cards for spaced repetition
-- ============================================================================

CREATE TABLE micro_cards (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    course_id UUID,
    lesson_id UUID,
    front TEXT NOT NULL CHECK (char_length(front) BETWEEN 1 AND 2000),
    back TEXT NOT NULL CHECK (char_length(back) BETWEEN 1 AND 4000),
    media_key TEXT
        CHECK (media_key IS NULL OR char_length(media_key) BETWEEN 1 AND 1024),
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX micro_cards_tenant_idx ON micro_cards (tenant_id);
CREATE INDEX micro_cards_tenant_course_idx
    ON micro_cards (tenant_id, course_id) WHERE course_id IS NOT NULL;
CREATE INDEX micro_cards_tenant_lesson_idx
    ON micro_cards (tenant_id, lesson_id) WHERE lesson_id IS NOT NULL;

ALTER TABLE micro_cards ENABLE ROW LEVEL SECURITY;
ALTER TABLE micro_cards FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON micro_cards
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON micro_cards TO aulalite_app;

-- ============================================================================
-- srs_schedules — SM-2 spaced repetition state per (user, card)
-- ============================================================================

CREATE TABLE srs_schedules (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    card_id UUID NOT NULL REFERENCES micro_cards(id) ON DELETE CASCADE,
    ease NUMERIC(4,2) NOT NULL DEFAULT 2.50 CHECK (ease >= 1.30),
    interval_days INTEGER NOT NULL DEFAULT 0 CHECK (interval_days >= 0),
    reps INTEGER NOT NULL DEFAULT 0 CHECK (reps >= 0),
    lapses INTEGER NOT NULL DEFAULT 0 CHECK (lapses >= 0),
    due_on DATE NOT NULL DEFAULT CURRENT_DATE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id, card_id)
);

CREATE INDEX srs_schedules_tenant_user_due_idx
    ON srs_schedules (tenant_id, user_id, due_on);
CREATE INDEX srs_schedules_card_idx ON srs_schedules (card_id);

ALTER TABLE srs_schedules ENABLE ROW LEVEL SECURITY;
ALTER TABLE srs_schedules FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON srs_schedules
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON srs_schedules TO aulalite_app;

-- ============================================================================
-- xp_events — already exists since gamification (20260610000034) with
-- tenant_id/user_id/course_id/kind/points/dedup_key/created_at. Phase B only
-- adds the free-form `meta` jsonb column; the quiz/micro/streak kinds and the
-- leaderboard read the existing table so both XP sources stay in one ledger.
-- ============================================================================

ALTER TABLE xp_events
    ADD COLUMN IF NOT EXISTS meta JSONB NOT NULL DEFAULT '{}'::jsonb;

-- ============================================================================
-- a11y_alts — captions / alt text / transcripts / translations per asset
-- ============================================================================

CREATE TABLE a11y_alts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    file_asset_id UUID,
    kind TEXT NOT NULL
        CHECK (kind IN ('caption', 'alttext', 'transcript', 'translation')),
    lang TEXT NOT NULL DEFAULT 'en' CHECK (char_length(lang) BETWEEN 1 AND 16),
    text TEXT NOT NULL CHECK (char_length(text) BETWEEN 1 AND 20000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'approved')),
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX a11y_alts_tenant_idx ON a11y_alts (tenant_id);
CREATE INDEX a11y_alts_tenant_kind_status_idx
    ON a11y_alts (tenant_id, kind, status);
CREATE INDEX a11y_alts_asset_idx ON a11y_alts (file_asset_id)
    WHERE file_asset_id IS NOT NULL;

ALTER TABLE a11y_alts ENABLE ROW LEVEL SECURITY;
ALTER TABLE a11y_alts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON a11y_alts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON a11y_alts TO aulalite_app;

-- ============================================================================
-- translation_cache — deterministic read-through cache keyed by
-- (tenant, source_kind, source_id, target_lang); source_version tracks the
-- content revision the translation was generated against
-- ============================================================================

CREATE TABLE translation_cache (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    source_kind TEXT NOT NULL
        CHECK (char_length(source_kind) BETWEEN 1 AND 64),
    source_id UUID NOT NULL,
    source_version INTEGER NOT NULL DEFAULT 1 CHECK (source_version > 0),
    target_lang TEXT NOT NULL CHECK (char_length(target_lang) BETWEEN 1 AND 16),
    text TEXT NOT NULL CHECK (char_length(text) BETWEEN 1 AND 20000),
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, source_kind, source_id, target_lang)
);

CREATE INDEX translation_cache_tenant_idx ON translation_cache (tenant_id);
CREATE INDEX translation_cache_source_idx
    ON translation_cache (source_kind, source_id);

ALTER TABLE translation_cache ENABLE ROW LEVEL SECURITY;
ALTER TABLE translation_cache FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON translation_cache
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON translation_cache TO aulalite_app;
