-- migrations/20260911000002_erp_admissions.sql
-- Phase 2 ERP expansion: SIS + Admissions CRM (leads, applications, student
-- profiles/documents, transfer certificates).
--
-- Parent entities (tenants, users, programs, academic_years, batches,
-- file_assets) already exist, so references are real foreign keys:
--   * program_id       -> programs(id)
--   * academic_year_id -> academic_years(id)
--   * batch_id         -> batches(id)
--   * counsellor_id / author_id / verified_by / decided_by / issued_by
--                      -> users(id)
--   * file_asset_id    -> file_assets(id)
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the Phase 1 ERP
-- pattern (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows. Number
-- series (application_no, admission_no, tc_no) are unique per tenant and
-- generated app-side with a unique-violation retry (see erp_admissions.rs).
-- Forward-only: no DOWNGRADE path.
--
-- Migration order note: must run AFTER 20260911000001_erp_foundation
-- (programs, academic_years, batches).

-- ---------------------------------------------------------------------------
-- admission_leads — CRM pipeline for prospective students
-- stage flow: new -> contacted -> counselled -> applied -> offered
--           -> enrolled, with `lost` as a side exit (reopenable to contacted).
-- ---------------------------------------------------------------------------
CREATE TABLE admission_leads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    applicant_name TEXT NOT NULL CHECK (char_length(applicant_name) BETWEEN 1 AND 200),
    gender TEXT,
    dob DATE,
    phone TEXT,
    email TEXT,
    source TEXT NOT NULL DEFAULT 'walkin'
        CHECK (source IN ('walkin', 'website', 'referral', 'ads')),
    program_id UUID REFERENCES programs(id) ON DELETE SET NULL,
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
    stage TEXT NOT NULL DEFAULT 'new'
        CHECK (stage IN ('new', 'contacted', 'counselled', 'applied', 'offered', 'enrolled', 'lost')),
    counsellor_id UUID REFERENCES users(id) ON DELETE SET NULL,
    notes TEXT,
    next_followup_on DATE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX admission_leads_tenant_stage_idx ON admission_leads (tenant_id, stage);
CREATE INDEX admission_leads_tenant_counsellor_idx ON admission_leads (tenant_id, counsellor_id);
CREATE INDEX admission_leads_tenant_followup_idx ON admission_leads (tenant_id, next_followup_on);
CREATE INDEX admission_leads_tenant_year_idx ON admission_leads (tenant_id, academic_year_id);

ALTER TABLE admission_leads ENABLE ROW LEVEL SECURITY;
ALTER TABLE admission_leads FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON admission_leads
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON admission_leads TO aulalite_app;

-- ---------------------------------------------------------------------------
-- lead_followups — counsellor touch log per lead
-- ---------------------------------------------------------------------------
CREATE TABLE lead_followups (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    lead_id UUID NOT NULL REFERENCES admission_leads(id) ON DELETE CASCADE,
    author_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    channel TEXT NOT NULL DEFAULT 'call'
        CHECK (channel IN ('call', 'sms', 'whatsapp', 'email', 'visit', 'other')),
    note TEXT NOT NULL CHECK (char_length(note) BETWEEN 1 AND 4000),
    next_followup_on DATE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX lead_followups_tenant_lead_idx ON lead_followups (tenant_id, lead_id);
CREATE INDEX lead_followups_lead_created_idx ON lead_followups (lead_id, created_at DESC);

ALTER TABLE lead_followups ENABLE ROW LEVEL SECURITY;
ALTER TABLE lead_followups FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON lead_followups
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON lead_followups TO aulalite_app;

-- ---------------------------------------------------------------------------
-- applications — formal admission applications (optionally linked to a lead)
-- status flow: submitted -> under_review -> offered -> accepted, with
-- rejected / withdrawn as exits. Conversion to a student requires `accepted`.
-- ---------------------------------------------------------------------------
CREATE TABLE applications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    lead_id UUID REFERENCES admission_leads(id) ON DELETE SET NULL,
    application_no TEXT NOT NULL CHECK (char_length(application_no) BETWEEN 1 AND 64),
    applicant_name TEXT NOT NULL CHECK (char_length(applicant_name) BETWEEN 1 AND 200),
    dob DATE,
    program_id UUID NOT NULL REFERENCES programs(id) ON DELETE RESTRICT,
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
    batch_id UUID REFERENCES batches(id) ON DELETE SET NULL,
    status TEXT NOT NULL DEFAULT 'submitted'
        CHECK (status IN ('submitted', 'under_review', 'offered', 'accepted', 'rejected', 'withdrawn')),
    form_data JSONB NOT NULL DEFAULT '{}'::jsonb,
    documents JSONB NOT NULL DEFAULT '[]'::jsonb,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at TIMESTAMPTZ,
    decided_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, application_no)
);

CREATE INDEX applications_tenant_status_idx ON applications (tenant_id, status);
CREATE INDEX applications_tenant_lead_idx ON applications (tenant_id, lead_id);
CREATE INDEX applications_tenant_year_idx ON applications (tenant_id, academic_year_id);

ALTER TABLE applications ENABLE ROW LEVEL SECURITY;
ALTER TABLE applications FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON applications
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON applications TO aulalite_app;

-- ---------------------------------------------------------------------------
-- student_profiles — SIS record, one per (tenant, user)
-- ---------------------------------------------------------------------------
CREATE TABLE student_profiles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    admission_no TEXT NOT NULL CHECK (char_length(admission_no) BETWEEN 1 AND 64),
    roll_no TEXT,
    batch_id UUID REFERENCES batches(id) ON DELETE SET NULL,
    program_id UUID NOT NULL REFERENCES programs(id) ON DELETE RESTRICT,
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
    admission_date DATE NOT NULL DEFAULT CURRENT_DATE,
    category TEXT,
    blood_group TEXT,
    guardian JSONB NOT NULL DEFAULT '{}'::jsonb,
    address JSONB NOT NULL DEFAULT '{}'::jsonb,
    previous_school TEXT,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'alumni', 'tc_issued', 'dropped')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id),
    UNIQUE (tenant_id, admission_no)
);

CREATE INDEX student_profiles_tenant_status_idx ON student_profiles (tenant_id, status);
CREATE INDEX student_profiles_tenant_batch_idx ON student_profiles (tenant_id, batch_id);
CREATE INDEX student_profiles_tenant_year_idx ON student_profiles (tenant_id, academic_year_id);
CREATE INDEX student_profiles_user_idx ON student_profiles (user_id);

ALTER TABLE student_profiles ENABLE ROW LEVEL SECURITY;
ALTER TABLE student_profiles FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON student_profiles
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON student_profiles TO aulalite_app;

-- ---------------------------------------------------------------------------
-- student_documents — supporting docs per student profile
-- ---------------------------------------------------------------------------
CREATE TABLE student_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    student_profile_id UUID NOT NULL REFERENCES student_profiles(id) ON DELETE CASCADE,
    doc_type TEXT NOT NULL CHECK (char_length(doc_type) BETWEEN 1 AND 100),
    file_asset_id UUID REFERENCES file_assets(id) ON DELETE SET NULL,
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    verified_by UUID REFERENCES users(id) ON DELETE SET NULL,
    verified_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX student_documents_tenant_profile_idx
    ON student_documents (tenant_id, student_profile_id);
CREATE INDEX student_documents_profile_idx ON student_documents (student_profile_id);

ALTER TABLE student_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE student_documents FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON student_documents
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON student_documents TO aulalite_app;

-- ---------------------------------------------------------------------------
-- tc_certificates — transfer certificates; one per student, issuing flips the
-- profile to `tc_issued` (transactionally, in the handler).
-- ---------------------------------------------------------------------------
CREATE TABLE tc_certificates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    student_profile_id UUID NOT NULL REFERENCES student_profiles(id) ON DELETE CASCADE UNIQUE,
    tc_no TEXT NOT NULL CHECK (char_length(tc_no) BETWEEN 1 AND 64),
    issued_on DATE NOT NULL DEFAULT CURRENT_DATE,
    reason TEXT,
    last_class TEXT,
    conduct TEXT,
    dues_cleared BOOLEAN NOT NULL DEFAULT FALSE,
    issued_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, tc_no)
);

CREATE INDEX tc_certificates_tenant_idx ON tc_certificates (tenant_id);

ALTER TABLE tc_certificates ENABLE ROW LEVEL SECURITY;
ALTER TABLE tc_certificates FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tc_certificates
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON tc_certificates TO aulalite_app;
