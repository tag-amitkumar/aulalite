-- Course-invitation tokens are now session-minting bearers (contextual invite
-- emails + token-accept sign-in), so `course_invitations.token` holds the
-- lowercase SHA-256 hex of the raw token, never the raw token itself. The raw
-- token exists only in the emailed accept URL; the Rust layer hashes before
-- inserting and before calling lookup_invitation_by_token.
--
-- No backfill: pending rows created before this migration hold raw tokens and
-- no longer resolve. Operators re-issue those invites (spec §8 rollout).

COMMENT ON COLUMN course_invitations.token IS
    'SHA-256 hex of the raw invite token (hashed at rest; raw token only in the emailed URL).';

-- Same shape and body as before; the argument is now the hash.
CREATE OR REPLACE FUNCTION lookup_invitation_by_token(p_token TEXT)
    RETURNS TABLE(
        invitation_id UUID,
        tenant_id UUID,
        course_id UUID,
        email CITEXT,
        role TEXT,
        status TEXT,
        expires_at TIMESTAMPTZ
    )
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    SET search_path = public, pg_temp
AS $$
    SELECT id, tenant_id, course_id, email, role, status, expires_at
      FROM course_invitations
     WHERE token = p_token
$$;

COMMENT ON FUNCTION lookup_invitation_by_token(TEXT) IS
    'Looks up a course invitation by the SHA-256 hex of its raw token (bypasses RLS).';
