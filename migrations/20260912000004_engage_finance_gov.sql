-- migrations/20260912000004_engage_finance_gov.sql
-- Phase D: WhatsApp engage (templates/outbox/prefs), fee dunning, finance
-- period locks, consent registry, BI dashboards, vendor DPAs.
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP foundation
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
--
-- Cross-table notes (same deferral precedent as 00006/00007):
--   * `wa_outbox.template` is a FK-LESS template NAME (not a FK to
--     wa_templates): outbox rows are an immutable send log and must survive
--     template renames/deletes.
--   * `dunning_rules.template` is likewise a FK-less template name.
--   * `wa_outbox.related_id` is a nullable UUID with no FK (points at an
--     invoice / admission / attendance row depending on `event_kind`).
--   * `fin_period_locks.academic_year_id` REFERENCES academic_years(id)
--     (exists since 00001).
--   * All `user_id` / `created_by` / `locked_by` columns reference users(id).
--   * `vendor_dpas.doc_key` is a nullable object-storage key (no FK to
--     file_assets: DPAs may live outside the asset pipeline).

-- ============================================================================
-- wa_templates — approved WhatsApp message templates ({{1}} style vars)
-- ============================================================================

CREATE TABLE wa_templates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 128),
    lang TEXT NOT NULL DEFAULT 'en' CHECK (char_length(lang) BETWEEN 1 AND 16),
    category TEXT NOT NULL
        CHECK (category IN ('fee', 'attendance', 'result', 'admission')),
    -- Body with positional vars, e.g. "Dear parent, fee of {{1}} due by {{2}}".
    -- The handler counts the highest {{N}} marker and requires exactly that
    -- many params on send.
    body_text TEXT NOT NULL CHECK (char_length(body_text) BETWEEN 1 AND 4000),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('draft', 'active', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX wa_templates_tenant_idx ON wa_templates (tenant_id);
CREATE INDEX wa_templates_tenant_category_idx ON wa_templates (tenant_id, category);
CREATE INDEX wa_templates_tenant_status_idx ON wa_templates (tenant_id, status);

ALTER TABLE wa_templates ENABLE ROW LEVEL SECURITY;
ALTER TABLE wa_templates FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON wa_templates
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON wa_templates TO aulalite_app;

-- ============================================================================
-- wa_outbox — send log / queue; mock sender flips queued -> sent
-- ============================================================================

CREATE TABLE wa_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    to_phone TEXT NOT NULL CHECK (char_length(to_phone) BETWEEN 1 AND 32),
    -- FK-less template NAME (see header note).
    template TEXT NOT NULL CHECK (char_length(template) BETWEEN 1 AND 128),
    params JSONB NOT NULL DEFAULT '[]'::jsonb,
    event_kind TEXT NOT NULL DEFAULT 'manual'
        CHECK (char_length(event_kind) BETWEEN 1 AND 64),
    related_id UUID,
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'sent', 'delivered', 'read', 'failed')),
    provider_msg_id TEXT,
    scheduled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    sent_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (sent_at IS NULL OR status <> 'queued')
);

CREATE INDEX wa_outbox_tenant_idx ON wa_outbox (tenant_id);
-- Hot read path: pending sends first, oldest scheduled first.
CREATE INDEX wa_outbox_tenant_status_scheduled_idx
    ON wa_outbox (tenant_id, status, scheduled_at);
CREATE INDEX wa_outbox_tenant_template_idx ON wa_outbox (tenant_id, template);
CREATE INDEX wa_outbox_related_idx ON wa_outbox (related_id)
    WHERE related_id IS NOT NULL;

ALTER TABLE wa_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE wa_outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON wa_outbox
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON wa_outbox TO aulalite_app;

-- ============================================================================
-- wa_prefs — per-user WhatsApp preferences (language, opt-out, quiet hours)
-- ============================================================================

CREATE TABLE wa_prefs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    lang TEXT NOT NULL DEFAULT 'en' CHECK (char_length(lang) BETWEEN 1 AND 16),
    opted_out BOOLEAN NOT NULL DEFAULT FALSE,
    quiet_hours JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id)
);

CREATE INDEX wa_prefs_tenant_idx ON wa_prefs (tenant_id);
CREATE INDEX wa_prefs_user_idx ON wa_prefs (user_id);

ALTER TABLE wa_prefs ENABLE ROW LEVEL SECURITY;
ALTER TABLE wa_prefs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON wa_prefs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON wa_prefs TO aulalite_app;

-- ============================================================================
-- dunning_rules — overdue-fee reminder rules + dunning_runs (run history)
-- ============================================================================

CREATE TABLE dunning_rules (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    min_days_overdue INTEGER NOT NULL CHECK (min_days_overdue >= 0),
    max_days INTEGER CHECK (max_days IS NULL OR max_days >= 0),
    channel TEXT NOT NULL CHECK (channel IN ('wa', 'sms', 'email')),
    -- FK-less wa_templates NAME (see header note).
    template TEXT NOT NULL CHECK (char_length(template) BETWEEN 1 AND 128),
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name),
    CHECK (max_days IS NULL OR max_days >= min_days_overdue)
);

CREATE INDEX dunning_rules_tenant_idx ON dunning_rules (tenant_id);
CREATE INDEX dunning_rules_tenant_active_idx ON dunning_rules (tenant_id, active);

ALTER TABLE dunning_rules ENABLE ROW LEVEL SECURITY;
ALTER TABLE dunning_rules FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON dunning_rules
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON dunning_rules TO aulalite_app;

CREATE TABLE dunning_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    rule_id UUID NOT NULL REFERENCES dunning_rules(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'completed'
        CHECK (status IN ('running', 'completed', 'failed')),
    -- e.g. {"scanned": 42, "queued": 40, "min_days_overdue": 7}.
    stats JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX dunning_runs_tenant_idx ON dunning_runs (tenant_id);
CREATE INDEX dunning_runs_rule_idx ON dunning_runs (rule_id, created_at DESC);

ALTER TABLE dunning_runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE dunning_runs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON dunning_runs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON dunning_runs TO aulalite_app;

-- ============================================================================
-- fin_period_locks — finance period locks per academic year
-- ============================================================================

CREATE TABLE fin_period_locks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE CASCADE,
    locked BOOLEAN NOT NULL DEFAULT FALSE,
    locked_by UUID REFERENCES users(id) ON DELETE SET NULL,
    locked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, academic_year_id)
);

CREATE INDEX fin_period_locks_tenant_idx ON fin_period_locks (tenant_id);
CREATE INDEX fin_period_locks_year_idx ON fin_period_locks (academic_year_id);

ALTER TABLE fin_period_locks ENABLE ROW LEVEL SECURITY;
ALTER TABLE fin_period_locks FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fin_period_locks
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON fin_period_locks TO aulalite_app;

-- ============================================================================
-- consent_registry — per-user purpose consents (photos, biometric, ...)
-- ============================================================================

CREATE TABLE consent_registry (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    purpose TEXT NOT NULL
        CHECK (purpose IN ('attendance', 'photos', 'fees', 'biometric', 'gps', 'ai')),
    status TEXT NOT NULL DEFAULT 'granted'
        CHECK (status IN ('granted', 'withdrawn')),
    method TEXT NOT NULL DEFAULT 'self'
        CHECK (char_length(method) BETWEEN 1 AND 64),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id, purpose)
);

CREATE INDEX consent_registry_tenant_idx ON consent_registry (tenant_id);
CREATE INDEX consent_registry_tenant_user_idx ON consent_registry (tenant_id, user_id);
CREATE INDEX consent_registry_tenant_purpose_idx
    ON consent_registry (tenant_id, purpose, status);

ALTER TABLE consent_registry ENABLE ROW LEVEL SECURITY;
ALTER TABLE consent_registry FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON consent_registry
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON consent_registry TO aulalite_app;

-- ============================================================================
-- bi_dashboards — saved BI dashboard definitions (jsonb passthrough)
-- ============================================================================

CREATE TABLE bi_dashboards (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    definition JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by UUID NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX bi_dashboards_tenant_idx ON bi_dashboards (tenant_id);
CREATE INDEX bi_dashboards_created_by_idx ON bi_dashboards (created_by);

ALTER TABLE bi_dashboards ENABLE ROW LEVEL SECURITY;
ALTER TABLE bi_dashboards FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON bi_dashboards
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON bi_dashboards TO aulalite_app;

-- ============================================================================
-- vendor_dpas — vendor data-processing agreements
-- ============================================================================

CREATE TABLE vendor_dpas (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    vendor TEXT NOT NULL CHECK (char_length(vendor) BETWEEN 1 AND 200),
    scope TEXT NOT NULL CHECK (char_length(scope) BETWEEN 1 AND 2000),
    signed_on DATE,
    expires_on DATE,
    doc_key TEXT CHECK (doc_key IS NULL OR char_length(doc_key) BETWEEN 1 AND 1024),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, vendor),
    CHECK (expires_on IS NULL OR signed_on IS NULL OR expires_on >= signed_on)
);

CREATE INDEX vendor_dpas_tenant_idx ON vendor_dpas (tenant_id);
CREATE INDEX vendor_dpas_tenant_expires_idx ON vendor_dpas (tenant_id, expires_on)
    WHERE expires_on IS NOT NULL;

ALTER TABLE vendor_dpas ENABLE ROW LEVEL SECURITY;
ALTER TABLE vendor_dpas FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON vendor_dpas
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON vendor_dpas TO aulalite_app;
