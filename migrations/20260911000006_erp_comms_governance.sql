-- migrations/20260911000006_erp_comms_governance.sql
-- Phase 6 ERP expansion: comms + governance — circulars (org-wide notices with
-- read receipts), PTM (parent-teacher meeting slots + bookings), grievances
-- (ticketed complaints with comments + status workflow), document vault
-- (student/staff KYC records), and compliance reports (UDISE/AISHE/board/GST).
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the Phase 1 ERP
-- foundation (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so
-- the non-bypass `aulalite_app` role only ever sees its own tenant's rows.
--
-- NOTE on cross-phase references: this repo has no `student_profiles` table
-- yet, so `ptm_bookings.student_profile_id` and
-- `document_vault.student_profile_id` are plain UUIDs (no FK) until that phase
-- lands and can add the constraints — the same deferral precedent as Phase 4
-- (`20260911000004_erp_hr_timetable.sql`). `batch_id` references the existing
-- `batches(id)`; `staff_profile_id` references `staff_profiles(id)`;
-- `academic_year_id` references `academic_years(id)`; `file_asset_id`
-- references `file_assets(id)`; all `*_by` / `teacher_id` / `parent_id` /
-- `raised_by` / `assigned_to` / `author_id` / `owner_user_id` / `verified_by` /
-- `generated_by` reference `users(id)`.
--
-- PTM overbooking is enforced in the handler (an atomic
-- INSERT ... SELECT ... WHERE booked_count < capacity under a FOR UPDATE slot
-- lock, plus the partial-unique index below), not via an EXCLUDE constraint,
-- so this migration needs no extra extensions.

-- ============================================================================
-- Circulars — org-wide notices (all/staff/students/parents/batch/program/campus)
-- ============================================================================

CREATE TABLE circulars (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 300),
    -- Sanitized app-side before persistence (see handlers::erp_comms: the
    -- shared sanitize service strips executable HTML); stored so any renderer
    -- is safe even without re-escaping.
    body_html TEXT NOT NULL,
    audience TEXT NOT NULL DEFAULT 'all'
        CHECK (audience IN ('all', 'staff', 'students', 'parents', 'batch', 'program', 'campus')),
    -- Targeting detail for batch/program/campus audiences, e.g.
    -- {"batch_id": "<uuid>"} / {"program_id": "<uuid>"} / {"campus_id": "<uuid>"}.
    audience_filter JSONB NOT NULL DEFAULT '{}'::jsonb,
    published_by UUID NOT NULL REFERENCES users(id),
    published_at TIMESTAMPTZ,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('normal', 'urgent')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (published_at IS NULL OR status <> 'draft')
);

CREATE INDEX circulars_tenant_idx ON circulars (tenant_id);
-- Hot read path: newest published first, optionally filtered by status.
CREATE INDEX circulars_tenant_status_published_idx
    ON circulars (tenant_id, status, published_at DESC NULLS LAST);
CREATE INDEX circulars_tenant_audience_idx ON circulars (tenant_id, audience);

ALTER TABLE circulars ENABLE ROW LEVEL SECURITY;
ALTER TABLE circulars FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON circulars
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON circulars TO aulalite_app;

-- ============================================================================
-- circular_reads — read receipts; one row per (circular, reader)
-- ============================================================================

CREATE TABLE circular_reads (
    circular_id UUID NOT NULL REFERENCES circulars(id) ON DELETE CASCADE,
    -- Denormalized tenant for RLS (the join parent carries the canonical one).
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    read_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (circular_id, user_id)
);

CREATE INDEX circular_reads_tenant_user_idx ON circular_reads (tenant_id, user_id);

ALTER TABLE circular_reads ENABLE ROW LEVEL SECURITY;
ALTER TABLE circular_reads FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON circular_reads
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON circular_reads TO aulalite_app;

-- ============================================================================
-- PTM: ptm_slots (meeting windows offered by a teacher) + ptm_bookings
-- ============================================================================

CREATE TABLE ptm_slots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 300),
    batch_id UUID REFERENCES batches(id) ON DELETE SET NULL,
    teacher_id UUID NOT NULL REFERENCES users(id),
    slot_on TIMESTAMPTZ NOT NULL,
    duration_mins INTEGER NOT NULL CHECK (duration_mins > 0 AND duration_mins <= 480),
    capacity INTEGER NOT NULL CHECK (capacity > 0 AND capacity <= 100000),
    location TEXT,
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'closed', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ptm_slots_tenant_idx ON ptm_slots (tenant_id);
-- Supports the bookable-window list: WHERE tenant AND status='open' ORDER BY slot_on.
CREATE INDEX ptm_slots_tenant_status_on_idx
    ON ptm_slots (tenant_id, status, slot_on);
CREATE INDEX ptm_slots_teacher_idx ON ptm_slots (teacher_id, slot_on);
CREATE INDEX ptm_slots_batch_idx ON ptm_slots (batch_id);

ALTER TABLE ptm_slots ENABLE ROW LEVEL SECURITY;
ALTER TABLE ptm_slots FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ptm_slots
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ptm_slots TO aulalite_app;

CREATE TABLE ptm_bookings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    slot_id UUID NOT NULL REFERENCES ptm_slots(id) ON DELETE CASCADE,
    -- Deferred FK: no student_profiles table yet (see header NOTE).
    student_profile_id UUID NOT NULL,
    -- Set when a parent (ParentRead) books on behalf of their child.
    parent_id UUID REFERENCES users(id) ON DELETE SET NULL,
    -- Who clicked "book" (audit); lets learners list their own bookings.
    booked_by UUID NOT NULL REFERENCES users(id),
    status TEXT NOT NULL DEFAULT 'booked'
        CHECK (status IN ('booked', 'attended', 'cancelled', 'no_show')),
    notes TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- A student holds at most one ACTIVE booking per slot; cancelling frees the
-- seat for a re-book. (Capacity itself is guarded atomically in the handler.)
CREATE UNIQUE INDEX ptm_bookings_one_active_per_slot
    ON ptm_bookings (slot_id, student_profile_id)
    WHERE status = 'booked';

CREATE INDEX ptm_bookings_tenant_idx ON ptm_bookings (tenant_id);
CREATE INDEX ptm_bookings_slot_status_idx ON ptm_bookings (slot_id, status);
CREATE INDEX ptm_bookings_booked_by_idx ON ptm_bookings (booked_by);
CREATE INDEX ptm_bookings_parent_idx ON ptm_bookings (parent_id);

ALTER TABLE ptm_bookings ENABLE ROW LEVEL SECURITY;
ALTER TABLE ptm_bookings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ptm_bookings
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON ptm_bookings TO aulalite_app;

-- ============================================================================
-- Grievances — ticketed complaints + internal/public comments
-- ============================================================================

CREATE TABLE grievances (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    -- Human-facing number, unique per tenant (app-generated `GRV-XXXXXXXX`).
    ticket_no TEXT NOT NULL CHECK (char_length(ticket_no) BETWEEN 1 AND 32),
    raised_by UUID NOT NULL REFERENCES users(id),
    category TEXT NOT NULL
        CHECK (category IN ('academic', 'fees', 'transport', 'bullying', 'facility', 'other')),
    subject TEXT NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 300),
    description TEXT NOT NULL DEFAULT '',
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('low', 'normal', 'high', 'urgent')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'in_review', 'resolved', 'closed', 'reopened')),
    assigned_to UUID REFERENCES users(id) ON DELETE SET NULL,
    sla_due_on DATE,
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, ticket_no)
);

CREATE INDEX grievances_tenant_idx ON grievances (tenant_id);
CREATE INDEX grievances_tenant_status_idx ON grievances (tenant_id, status);
CREATE INDEX grievances_raised_by_idx ON grievances (raised_by);
CREATE INDEX grievances_assigned_to_idx ON grievances (assigned_to)
    WHERE assigned_to IS NOT NULL;

ALTER TABLE grievances ENABLE ROW LEVEL SECURITY;
ALTER TABLE grievances FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON grievances
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON grievances TO aulalite_app;

CREATE TABLE grievance_comments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    grievance_id UUID NOT NULL REFERENCES grievances(id) ON DELETE CASCADE,
    author_id UUID NOT NULL REFERENCES users(id),
    body TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 5000),
    -- Internal staff notes are hidden from the raiser (filtered in the handler).
    is_internal BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX grievance_comments_tenant_idx ON grievance_comments (tenant_id);
-- Supports the thread read: WHERE grievance_id = $1 ORDER BY created_at.
CREATE INDEX grievance_comments_thread_idx
    ON grievance_comments (grievance_id, created_at);

ALTER TABLE grievance_comments ENABLE ROW LEVEL SECURITY;
ALTER TABLE grievance_comments FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON grievance_comments
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON grievance_comments TO aulalite_app;

-- ============================================================================
-- document_vault — student/staff KYC records (aadhaar, marksheets, ...)
-- ============================================================================

CREATE TABLE document_vault (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    owner_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    -- Deferred FK: no student_profiles table yet (see header NOTE).
    student_profile_id UUID,
    staff_profile_id UUID REFERENCES staff_profiles(id) ON DELETE SET NULL,
    doc_type TEXT NOT NULL
        CHECK (doc_type IN ('aadhaar', 'birth_cert', 'marksheet', 'caste', 'income', 'address', 'other')),
    file_asset_id UUID REFERENCES file_assets(id) ON DELETE SET NULL,
    storage_key TEXT NOT NULL CHECK (char_length(storage_key) BETWEEN 1 AND 1024),
    verified BOOLEAN NOT NULL DEFAULT false,
    verified_by UUID REFERENCES users(id) ON DELETE SET NULL,
    verified_at TIMESTAMPTZ,
    expires_on DATE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (verified = false OR verified_by IS NOT NULL)
);

CREATE INDEX document_vault_tenant_idx ON document_vault (tenant_id);
CREATE INDEX document_vault_owner_idx ON document_vault (owner_user_id);
CREATE INDEX document_vault_tenant_type_idx ON document_vault (tenant_id, doc_type);
CREATE INDEX document_vault_student_profile_idx ON document_vault (student_profile_id)
    WHERE student_profile_id IS NOT NULL;
CREATE INDEX document_vault_staff_profile_idx ON document_vault (staff_profile_id)
    WHERE staff_profile_id IS NOT NULL;

ALTER TABLE document_vault ENABLE ROW LEVEL SECURITY;
ALTER TABLE document_vault FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_vault
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON document_vault TO aulalite_app;

-- ============================================================================
-- compliance_reports — generated filings (UDISE/AISHE/board/GST/audit)
-- ============================================================================

CREATE TABLE compliance_reports (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    report_type TEXT NOT NULL
        CHECK (report_type IN ('udise', 'aishe', 'board', 'gst', 'audit')),
    academic_year_id UUID REFERENCES academic_years(id) ON DELETE SET NULL,
    -- Snapshot of the generated figures (row counts, aggregates, ...).
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    generated_by UUID NOT NULL REFERENCES users(id),
    generated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    file_asset_id UUID REFERENCES file_assets(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX compliance_reports_tenant_idx ON compliance_reports (tenant_id);
CREATE INDEX compliance_reports_tenant_type_idx
    ON compliance_reports (tenant_id, report_type, generated_at DESC);

ALTER TABLE compliance_reports ENABLE ROW LEVEL SECURITY;
ALTER TABLE compliance_reports FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON compliance_reports
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON compliance_reports TO aulalite_app;
