-- migrations/20260911000001_erp_foundation.sql
-- Phase 1 ERP foundation: multi-campus structure, academic calendar, programs,
-- batches (sections) and batch enrollments.
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the courses pattern
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
-- Unique constraints are scoped to tenant; indexes cover (tenant_id, ...).

-- ---------------------------------------------------------------------------
-- campuses — physical branches of the institution
-- ---------------------------------------------------------------------------
CREATE TABLE campuses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    code TEXT NOT NULL CHECK (char_length(code) BETWEEN 1 AND 64),
    address TEXT,
    phone TEXT,
    principal TEXT,
    is_main BOOLEAN NOT NULL DEFAULT FALSE,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, code)
);

CREATE INDEX campuses_tenant_idx ON campuses (tenant_id);
CREATE INDEX campuses_tenant_active_idx ON campuses (tenant_id, active);

ALTER TABLE campuses ENABLE ROW LEVEL SECURITY;
ALTER TABLE campuses FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON campuses
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON campuses TO aulalite_app;

-- ---------------------------------------------------------------------------
-- academic_years — e.g. 2026-27; exactly one current per tenant
-- ---------------------------------------------------------------------------
CREATE TABLE academic_years (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    starts_on DATE NOT NULL,
    ends_on DATE NOT NULL,
    CHECK (starts_on < ends_on),
    is_current BOOLEAN NOT NULL DEFAULT FALSE,
    status TEXT NOT NULL DEFAULT 'upcoming'
        CHECK (status IN ('upcoming', 'ongoing', 'completed', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX academic_years_tenant_idx ON academic_years (tenant_id);
-- Hard guarantee: at most one current year per tenant (the handler flips the
-- flag transactionally; this index makes violations impossible even on races).
CREATE UNIQUE INDEX academic_years_one_current_per_tenant
    ON academic_years (tenant_id) WHERE is_current;

ALTER TABLE academic_years ENABLE ROW LEVEL SECURITY;
ALTER TABLE academic_years FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON academic_years
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON academic_years TO aulalite_app;

-- ---------------------------------------------------------------------------
-- terms — semesters/trimesters inside an academic year
-- ---------------------------------------------------------------------------
CREATE TABLE terms (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    starts_on DATE NOT NULL,
    ends_on DATE NOT NULL,
    CHECK (starts_on < ends_on),
    is_current BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, academic_year_id, name)
);

CREATE INDEX terms_tenant_year_idx ON terms (tenant_id, academic_year_id);

ALTER TABLE terms ENABLE ROW LEVEL SECURITY;
ALTER TABLE terms FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON terms
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON terms TO aulalite_app;

-- ---------------------------------------------------------------------------
-- programs — courses of study (XII-Science, B.Tech CSE, Montessori, ...)
-- ---------------------------------------------------------------------------
CREATE TABLE programs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    campus_id UUID REFERENCES campuses(id) ON DELETE SET NULL,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    code TEXT NOT NULL CHECK (char_length(code) BETWEEN 1 AND 64),
    level TEXT NOT NULL
        CHECK (level IN ('pre-primary', 'primary', 'secondary', 'sr-secondary', 'ug', 'pg', 'diploma')),
    duration_months INTEGER NOT NULL CHECK (duration_months > 0),
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, code)
);

CREATE INDEX programs_tenant_idx ON programs (tenant_id);
CREATE INDEX programs_tenant_campus_idx ON programs (tenant_id, campus_id);

ALTER TABLE programs ENABLE ROW LEVEL SECURITY;
ALTER TABLE programs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON programs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON programs TO aulalite_app;

-- ---------------------------------------------------------------------------
-- batches — sections/classes, e.g. XII-A: one program + year + campus cohort
-- ---------------------------------------------------------------------------
CREATE TABLE batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    program_id UUID NOT NULL REFERENCES programs(id) ON DELETE RESTRICT,
    academic_year_id UUID NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
    campus_id UUID NOT NULL REFERENCES campuses(id) ON DELETE RESTRICT,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    room TEXT,
    capacity INTEGER NOT NULL DEFAULT 60 CHECK (capacity > 0),
    class_teacher_id UUID REFERENCES users(id) ON DELETE SET NULL,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, program_id, academic_year_id, name)
);

CREATE INDEX batches_tenant_program_idx ON batches (tenant_id, program_id);
CREATE INDEX batches_tenant_year_campus_idx ON batches (tenant_id, academic_year_id, campus_id);

ALTER TABLE batches ENABLE ROW LEVEL SECURITY;
ALTER TABLE batches FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON batches
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON batches TO aulalite_app;

-- ---------------------------------------------------------------------------
-- batch_enrollments — user membership in a batch (section)
-- ---------------------------------------------------------------------------
CREATE TABLE batch_enrollments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    batch_id UUID NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT 'student'
        CHECK (role IN ('student', 'teacher', 'ta')),
    enrolled_on DATE NOT NULL DEFAULT CURRENT_DATE,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'completed', 'dropped', 'transferred')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (batch_id, user_id)
);

CREATE INDEX batch_enrollments_tenant_batch_idx ON batch_enrollments (tenant_id, batch_id);
CREATE INDEX batch_enrollments_tenant_user_idx ON batch_enrollments (tenant_id, user_id);
CREATE INDEX batch_enrollments_batch_status_idx ON batch_enrollments (batch_id, status);

ALTER TABLE batch_enrollments ENABLE ROW LEVEL SECURITY;
ALTER TABLE batch_enrollments FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON batch_enrollments
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON batch_enrollments TO aulalite_app;
