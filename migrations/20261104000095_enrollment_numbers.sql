-- migrations/20261104000095_enrollment_numbers.sql
--
-- Organization-entered student enrollment numbers (for example an institute
-- roll number). The organization types the number when it invites a student
-- (stored on the pending invitation) or later on the student's membership.
-- A number identifies one student within one organization: uniqueness is
-- case-insensitive per tenant, across memberships and across pending
-- invitations; handlers also check across both tables under the tenant lock.
-- Shape mirrors `services::validate::normalize_enrollment_number`.

ALTER TABLE tenant_memberships
    ADD COLUMN enrollment_number TEXT
    CHECK (enrollment_number IS NULL
           OR enrollment_number ~ '^[A-Za-z0-9][A-Za-z0-9/_.-]{0,39}$');

CREATE UNIQUE INDEX tenant_memberships_enrollment_number_unique
    ON tenant_memberships (tenant_id, lower(enrollment_number))
    WHERE enrollment_number IS NOT NULL;

ALTER TABLE tenant_invitations
    ADD COLUMN enrollment_number TEXT
    CHECK (enrollment_number IS NULL
           OR (role = 'student'
               AND enrollment_number ~ '^[A-Za-z0-9][A-Za-z0-9/_.-]{0,39}$'));

CREATE UNIQUE INDEX tenant_invitations_pending_enrollment_number_unique
    ON tenant_invitations (tenant_id, lower(enrollment_number))
    WHERE status = 'pending' AND enrollment_number IS NOT NULL;
