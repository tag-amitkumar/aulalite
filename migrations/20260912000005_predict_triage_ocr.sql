-- migrations/20260912000005_predict_triage_ocr.sql
-- Phase E: predictive scoring + grievance triage queue + OCR intake.
--
--   * enrol_scores    — admission-funnel enrolment probability (logistic stub)
--   * dropout_scores  — per-student dropout risk (rules stub)
--   * fee_ptp         — fee promise-to-pay probability + collection segment
--   * triage_queue    — auto-classified grievance routing (keyword stub)
--   * ocr_jobs        — stubbed document OCR extraction + human review
--   * ocr_duplicates  — fingerprint log for duplicate-document detection
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP foundation
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
-- Unique constraints are scoped to tenant; indexes cover (tenant_id, ...).
--
-- Cross-table notes (FK-LESS references, same deferral precedent as
-- 00006/00007/00004-phaseD):
--   * `enrol_scores.lead_id` is a FK-less pointer to admission_leads(id):
--     scores are recomputable analytics SNAPSHOTS and must survive lead
--     pruning/re-creation without cascading deletes.
--   * `dropout_scores.student_profile_id` / `fee_ptp.student_profile_id` /
--     `ocr_duplicates.student_profile_id` are FK-less pointers to
--     student_profiles(id) for the same snapshot-survival reason.
--   * `triage_queue.grievance_id` is a NULLABLE FK-less pointer to
--     grievances(id): classify accepts EITHER a grievance_id OR raw text, and
--     text-only triage rows have no grievance to point at.
--   * `ocr_jobs.vault_doc_id` is a NULLABLE FK-less pointer to
--     document_vault(id): OCR intake may precede any vault registration.
--   * `triage_queue.assignee` / `ocr_jobs.requested_by` / `reviewed_by`
--     reference users(id).

-- ============================================================================
-- enrol_scores — enrolment-probability snapshot per admission lead
-- ============================================================================

CREATE TABLE enrol_scores (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- FK-less admission_leads(id) pointer (see header note).
    lead_id UUID NOT NULL,
    -- Probability of enrolment in [0, 1]; the handler recomputes idempotently.
    p_enrol NUMERIC(5, 4) NOT NULL CHECK (p_enrol >= 0 AND p_enrol <= 1),
    band TEXT NOT NULL CHECK (band IN ('rare', 'low', 'med', 'high')),
    -- Recompute inputs/outputs, e.g. {"touches": 3, "days_since_touch": 9,
    -- "source": "referral", "stage": "counselled", "signals": [...]}.
    drivers JSONB NOT NULL DEFAULT '{}'::jsonb,
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, lead_id)
);

CREATE INDEX enrol_scores_tenant_idx ON enrol_scores (tenant_id);
CREATE INDEX enrol_scores_tenant_band_idx ON enrol_scores (tenant_id, band);
CREATE INDEX enrol_scores_tenant_p_idx ON enrol_scores (tenant_id, p_enrol);

ALTER TABLE enrol_scores ENABLE ROW LEVEL SECURITY;
ALTER TABLE enrol_scores FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON enrol_scores
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON enrol_scores TO aulalite_app;

-- ============================================================================
-- dropout_scores — dropout-risk snapshot per student profile
-- ============================================================================

CREATE TABLE dropout_scores (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- FK-less student_profiles(id) pointer (see header note).
    student_profile_id UUID NOT NULL,
    -- Risk in [0, 1] from the deterministic rules stub.
    risk NUMERIC(4, 3) NOT NULL CHECK (risk >= 0 AND risk <= 1),
    drivers JSONB NOT NULL DEFAULT '{}'::jsonb,
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, student_profile_id)
);

CREATE INDEX dropout_scores_tenant_idx ON dropout_scores (tenant_id);
CREATE INDEX dropout_scores_tenant_risk_idx ON dropout_scores (tenant_id, risk DESC);

ALTER TABLE dropout_scores ENABLE ROW LEVEL SECURITY;
ALTER TABLE dropout_scores FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON dropout_scores
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON dropout_scores TO aulalite_app;

-- ============================================================================
-- fee_ptp — fee promise-to-pay probability + collection segment per student
-- ============================================================================

CREATE TABLE fee_ptp (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- FK-less student_profiles(id) pointer (see header note).
    student_profile_id UUID NOT NULL,
    -- On-time-payment probability in [0, 1] from the paid-late rules stub.
    ptp NUMERIC(4, 3) NOT NULL CHECK (ptp >= 0 AND ptp <= 1),
    -- Collection posture: gentle reminder / standard dunning / human touch.
    segment TEXT NOT NULL CHECK (segment IN ('polite', 'standard', 'human')),
    drivers JSONB NOT NULL DEFAULT '{}'::jsonb,
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, student_profile_id)
);

CREATE INDEX fee_ptp_tenant_idx ON fee_ptp (tenant_id);
CREATE INDEX fee_ptp_tenant_segment_idx ON fee_ptp (tenant_id, segment);

ALTER TABLE fee_ptp ENABLE ROW LEVEL SECURITY;
ALTER TABLE fee_ptp FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fee_ptp
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON fee_ptp TO aulalite_app;

-- ============================================================================
-- triage_queue — auto-classified grievance routing rows
-- ============================================================================

CREATE TABLE triage_queue (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- NULLABLE FK-less grievances(id) pointer: text-only classifications have
    -- no grievance row yet (see header note).
    grievance_id UUID,
    category TEXT NOT NULL
        CHECK (category IN ('fees', 'academic', 'transport', 'bullying', 'facility', 'other')),
    urgency TEXT NOT NULL CHECK (urgency IN ('low', 'norm', 'high')),
    assignee UUID REFERENCES users(id) ON DELETE SET NULL,
    sla_due DATE,
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'assigned', 'resolved')),
    -- Raw text for text-only classifications (NULL when sourced from a
    -- grievance, whose subject/description remain authoritative).
    source_text TEXT CHECK (source_text IS NULL OR char_length(source_text) BETWEEN 1 AND 5000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX triage_queue_tenant_idx ON triage_queue (tenant_id);
CREATE INDEX triage_queue_tenant_status_idx ON triage_queue (tenant_id, status);
CREATE INDEX triage_queue_tenant_urgency_idx ON triage_queue (tenant_id, urgency);
CREATE INDEX triage_queue_grievance_idx ON triage_queue (grievance_id)
    WHERE grievance_id IS NOT NULL;
CREATE INDEX triage_queue_assignee_idx ON triage_queue (assignee)
    WHERE assignee IS NOT NULL;

ALTER TABLE triage_queue ENABLE ROW LEVEL SECURITY;
ALTER TABLE triage_queue FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON triage_queue
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON triage_queue TO aulalite_app;

-- ============================================================================
-- ocr_jobs — stubbed OCR extraction jobs with human review workflow
-- status flow: pending -> review -> approved/rejected (running is reserved
-- for a future async engine; the stub extracts synchronously).
-- ============================================================================

CREATE TABLE ocr_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- NULLABLE FK-less document_vault(id) pointer (see header note).
    vault_doc_id UUID,
    file_key TEXT NOT NULL CHECK (char_length(file_key) BETWEEN 1 AND 1024),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'running', 'review', 'approved', 'rejected')),
    extracted JSONB NOT NULL DEFAULT '{}'::jsonb,
    mismatches JSONB NOT NULL DEFAULT '[]'::jsonb,
    requested_by UUID NOT NULL REFERENCES users(id),
    reviewed_by UUID REFERENCES users(id) ON DELETE SET NULL,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (reviewed_by IS NULL OR status IN ('approved', 'rejected'))
);

CREATE INDEX ocr_jobs_tenant_idx ON ocr_jobs (tenant_id);
CREATE INDEX ocr_jobs_tenant_status_idx ON ocr_jobs (tenant_id, status);
CREATE INDEX ocr_jobs_tenant_created_idx ON ocr_jobs (tenant_id, created_at DESC);
CREATE INDEX ocr_jobs_vault_doc_idx ON ocr_jobs (vault_doc_id)
    WHERE vault_doc_id IS NOT NULL;

ALTER TABLE ocr_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE ocr_jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ocr_jobs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ocr_jobs TO aulalite_app;

-- ============================================================================
-- ocr_duplicates — fingerprint log; a fingerprint shared by >1 job means the
-- same document was ingested more than once
-- ============================================================================

CREATE TABLE ocr_duplicates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- Normalized doc fingerprint, e.g. "aadhaar|john doe|2010-05-14".
    fingerprint TEXT NOT NULL CHECK (char_length(fingerprint) BETWEEN 1 AND 512),
    -- FK-less student_profiles(id) pointer, inherited from the vault doc when
    -- the job was linked to one.
    student_profile_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ocr_duplicates_tenant_idx ON ocr_duplicates (tenant_id);
CREATE INDEX ocr_duplicates_tenant_fp_idx ON ocr_duplicates (tenant_id, fingerprint);

ALTER TABLE ocr_duplicates ENABLE ROW LEVEL SECURITY;
ALTER TABLE ocr_duplicates FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ocr_duplicates
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ocr_duplicates TO aulalite_app;
