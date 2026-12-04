-- migrations/20261104000093_subjects.sql
--
-- Subjects group an organization's courses (e.g. "Physics"). A subject
-- belongs to exactly one organization; names are unique per organization,
-- case-insensitively. A course may reference one subject of ITS OWN
-- organization: the composite foreign key makes a cross-tenant reference
-- impossible at the database level, not just in handlers.

CREATE TABLE subjects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 120),
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX subjects_tenant_name_unique ON subjects (tenant_id, lower(name));

ALTER TABLE subjects ENABLE ROW LEVEL SECURITY;
ALTER TABLE subjects FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON subjects
    USING (tenant_id = (NULLIF(current_setting('app.tenant_id', true), ''))::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON subjects TO aulalite_app;

ALTER TABLE courses ADD COLUMN subject_id UUID;
ALTER TABLE courses
    ADD CONSTRAINT courses_subject_same_tenant
    FOREIGN KEY (tenant_id, subject_id) REFERENCES subjects (tenant_id, id);
CREATE INDEX courses_tenant_subject_idx ON courses (tenant_id, subject_id)
    WHERE subject_id IS NOT NULL;
