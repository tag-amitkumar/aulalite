-- migrations/20261104000096_enrollment_by_number.sql
--
-- "Enroll student in course" by enrollment number.
--
-- * course_memberships records who enrolled a student and how
--   (enrolled_by, enrollment_method) for the organization's enrollment
--   records. Other enrollment paths leave both NULL.
-- * pending_course_enrollments lets an organization enroll a student it has
--   invited but who has not signed up yet. The rows become real
--   course_memberships when the invitation is accepted at first sign-in, and
--   are discarded with the invitation.
-- * accept_tenant_invitations_for_email is re-created from migration
--   20260716000081 VERBATIM except for three additions: it reads the
--   invitation's enrollment_number, copies it onto a student membership
--   (skipping it, never failing sign-in, if another member holds it), and
--   materializes pending course enrollments for student invitations.

ALTER TABLE course_memberships
    ADD COLUMN enrolled_by UUID REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN enrollment_method TEXT
        CHECK (enrollment_method IS NULL OR enrollment_method = 'enrollment_number');

CREATE TABLE pending_course_enrollments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    invitation_id UUID NOT NULL REFERENCES tenant_invitations(id) ON DELETE CASCADE,
    course_id UUID NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (invitation_id, course_id)
);

CREATE INDEX pending_course_enrollments_tenant_idx
    ON pending_course_enrollments (tenant_id, created_at DESC);

ALTER TABLE pending_course_enrollments ENABLE ROW LEVEL SECURITY;
ALTER TABLE pending_course_enrollments FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON pending_course_enrollments
    USING (tenant_id = (NULLIF(current_setting('app.tenant_id', true), ''))::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON pending_course_enrollments TO aulalite_app;

CREATE OR REPLACE FUNCTION accept_tenant_invitations_for_email(
        p_user_id UUID,
        p_email TEXT
    )
    RETURNS INTEGER
    LANGUAGE plpgsql
    SECURITY DEFINER
    SET search_path = public, pg_temp
AS $$
DECLARE
    v_actor_user_id UUID := NULLIF(current_setting('app.user_id', true), '')::uuid;
    v_count INTEGER := 0;
    v_status TEXT;
    v_existing_role TEXT;
    r RECORD;
BEGIN
    IF p_user_id IS NULL
       OR v_actor_user_id IS DISTINCT FROM p_user_id
       OR NOT EXISTS (
        SELECT 1 FROM users u
         WHERE u.id = p_user_id
           AND u.deleted_at IS NULL
           AND u.identity_kind = 'global'
           AND u.identity_tenant_id IS NULL
           AND lower(u.email::text) = lower(p_email)
       ) THEN
        RAISE EXCEPTION 'invitation_identity_mismatch' USING ERRCODE = '42501';
    END IF;

    PERFORM t.id
      FROM tenants t
     WHERE t.id IN (
        SELECT DISTINCT ti.tenant_id
          FROM tenant_invitations ti
         WHERE ti.status = 'pending'
           AND lower(ti.email::text) = lower(p_email)
     )
     ORDER BY t.id
     FOR UPDATE;

    FOR r IN
        SELECT id, tenant_id, role, enrollment_number
          FROM tenant_invitations
         WHERE status = 'pending'
           AND lower(email::text) = lower(p_email)
         ORDER BY tenant_id, id
    LOOP
        v_status := NULL;
        v_existing_role := NULL;
        SELECT tm.status, tm.role INTO v_status, v_existing_role
          FROM tenant_memberships tm
         WHERE tm.tenant_id = r.tenant_id
           AND tm.user_id = p_user_id
         FOR UPDATE;

        IF v_status = 'suspended' THEN
            UPDATE tenant_invitations SET status = 'revoked' WHERE id = r.id;
            CONTINUE;
        END IF;

        -- Invitation acceptance is not a general membership-role editor. A
        -- lower-role invite must never demote an existing organization owner
        -- or administrator. The sole allowed privileged transition is an
        -- administrator claiming a platform-authored owner invitation.
        IF (v_existing_role = 'org_owner' AND r.role <> 'org_owner')
           OR (v_existing_role = 'org_admin'
               AND r.role NOT IN ('org_owner', 'org_admin')) THEN
            UPDATE tenant_invitations SET status = 'revoked' WHERE id = r.id;
            CONTINUE;
        END IF;

        -- Student invitations carry the organization's enrollment number. It is
        -- skipped (never fails sign-in) if another member took it meanwhile.
        INSERT INTO tenant_memberships (tenant_id, user_id, role, status, enrollment_number)
        VALUES (
            r.tenant_id, p_user_id, r.role, 'active',
            CASE WHEN r.role = 'student'
                      AND NOT EXISTS (
                          SELECT 1 FROM tenant_memberships x
                           WHERE x.tenant_id = r.tenant_id
                             AND x.user_id <> p_user_id
                             AND lower(x.enrollment_number) = lower(r.enrollment_number)
                      )
                 THEN r.enrollment_number
            END
        )
        ON CONFLICT (tenant_id, user_id) DO UPDATE
            SET role = EXCLUDED.role,
                status = 'active',
                enrollment_number = CASE
                    WHEN EXCLUDED.role = 'student'
                    THEN COALESCE(EXCLUDED.enrollment_number,
                                  tenant_memberships.enrollment_number)
                END,
                updated_at = now();

        UPDATE tenant_invitations
           SET status = 'accepted', accepted_at = now()
         WHERE id = r.id;

        IF r.role = 'student' THEN
            INSERT INTO course_memberships (
                course_id, user_id, tenant_id, role, status,
                enrolled_by, enrollment_method
            )
            SELECT p.course_id, p_user_id, r.tenant_id, 'student', 'active',
                   p.created_by, 'enrollment_number'
              FROM pending_course_enrollments p
             WHERE p.invitation_id = r.id
            ON CONFLICT (course_id, user_id) DO NOTHING;
            DELETE FROM pending_course_enrollments WHERE invitation_id = r.id;
        END IF;
        v_count := v_count + 1;
    END LOOP;
    RETURN v_count;
END;
$$;

REVOKE ALL ON FUNCTION accept_tenant_invitations_for_email(UUID, TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION accept_tenant_invitations_for_email(UUID, TEXT) TO aulalite;
GRANT EXECUTE ON FUNCTION accept_tenant_invitations_for_email(UUID, TEXT) TO aulalite_app;
