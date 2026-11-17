-- Member (tenant) and parent invitations gain an invite token so an emailed
-- accept link can establish the invitee's first session (contextual invite
-- emails + token-accept sign-in). Like course invitations, only the lowercase
-- SHA-256 hex of the raw token is stored; the raw token exists only in the
-- emailed accept URL.
--
-- Additive and backward compatible: the columns are nullable because rows
-- created before this migration have no token (they keep working through the
-- verified-email JIT acceptance). Every new or re-issued invitation sets one.
--
-- Neither table has an expiry column: these invitations stay valid while
-- `status = 'pending'`; acceptance or revocation invalidates the token.

ALTER TABLE tenant_invitations ADD COLUMN token TEXT;
ALTER TABLE tenant_invitations
    ADD CONSTRAINT tenant_invitations_token_key UNIQUE (token);
COMMENT ON COLUMN tenant_invitations.token IS
    'SHA-256 hex of the raw invite token (hashed at rest; NULL for pre-token rows).';

ALTER TABLE parent_invitations ADD COLUMN token TEXT;
ALTER TABLE parent_invitations
    ADD CONSTRAINT parent_invitations_token_key UNIQUE (token);
COMMENT ON COLUMN parent_invitations.token IS
    'SHA-256 hex of the raw invite token (hashed at rest; NULL for pre-token rows).';

-- RLS-bypass lookups by token hash, modeled on lookup_invitation_by_token:
-- the accept-session endpoint runs before any tenant is selected.
CREATE OR REPLACE FUNCTION lookup_tenant_invitation_by_token(p_token TEXT)
    RETURNS TABLE(
        invitation_id UUID,
        tenant_id UUID,
        email CITEXT,
        role TEXT,
        status TEXT,
        created_at TIMESTAMPTZ
    )
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    SET search_path = public, pg_temp
AS $$
    SELECT id, tenant_id, email, role, status, created_at
      FROM tenant_invitations
     WHERE token = p_token
$$;

REVOKE ALL ON FUNCTION lookup_tenant_invitation_by_token(TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION lookup_tenant_invitation_by_token(TEXT) TO aulalite;
GRANT EXECUTE ON FUNCTION lookup_tenant_invitation_by_token(TEXT) TO aulalite_app;

CREATE OR REPLACE FUNCTION lookup_parent_invitation_by_token(p_token TEXT)
    RETURNS TABLE(
        invitation_id UUID,
        tenant_id UUID,
        parent_email CITEXT,
        student_user_id UUID,
        status TEXT
    )
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    SET search_path = public, pg_temp
AS $$
    SELECT id, tenant_id, parent_email, student_user_id, status
      FROM parent_invitations
     WHERE token = p_token
$$;

REVOKE ALL ON FUNCTION lookup_parent_invitation_by_token(TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION lookup_parent_invitation_by_token(TEXT) TO aulalite;
GRANT EXECUTE ON FUNCTION lookup_parent_invitation_by_token(TEXT) TO aulalite_app;
