-- Contextual invite emails + token-accept: two definer-owned writes.
--
-- 1. Owner (org_owner) invitations are definer-only (trigger
--    authorize_org_owner_invitation, migration 081): the runtime role
--    `aulalite_app` cannot UPDATE them directly, so issuing the token for an
--    emailed owner invitation goes through this platform-admin-checked
--    SECURITY DEFINER function. Only the token hash is stored.
CREATE OR REPLACE FUNCTION platform_issue_owner_invitation_token(
    p_tenant_id UUID,
    p_email TEXT,
    p_token_hash TEXT
)
RETURNS BOOLEAN
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    v_actor UUID := NULLIF(current_setting('app.user_id', true), '')::uuid;
BEGIN
    IF v_actor IS NULL OR NOT EXISTS (
        SELECT 1 FROM users u
         WHERE u.id = v_actor
           AND u.is_platform_admin
           AND u.deleted_at IS NULL
           AND u.identity_kind = 'global'
           AND u.identity_tenant_id IS NULL
    ) THEN
        RAISE EXCEPTION 'platform_admin_required' USING ERRCODE = '42501';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid_token_hash' USING ERRCODE = '22023';
    END IF;

    UPDATE tenant_invitations
       SET token = p_token_hash
     WHERE tenant_id = p_tenant_id
       AND lower(email::text) = lower(BTRIM(p_email))
       AND role = 'org_owner'
       AND status = 'pending';
    RETURN FOUND;
END;
$$;

REVOKE ALL ON FUNCTION platform_issue_owner_invitation_token(UUID, TEXT, TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_issue_owner_invitation_token(UUID, TEXT, TEXT) TO aulalite;
GRANT EXECUTE ON FUNCTION platform_issue_owner_invitation_token(UUID, TEXT, TEXT) TO aulalite_app;

-- 2. Course invitations created before 20261114000010 hold the raw token,
--    which no longer resolves now that lookups hash first. Hash exactly those
--    rows (raw tokens are 43-char base64url; hashes are 64-char lowercase hex),
--    so links already emailed keep working. Idempotent.
CREATE OR REPLACE FUNCTION hash_legacy_course_invitation_tokens()
RETURNS INTEGER
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    v_count INTEGER;
BEGIN
    UPDATE course_invitations
       SET token = encode(sha256(convert_to(token, 'UTF8')), 'hex')
     WHERE token !~ '^[0-9a-f]{64}$';
    GET DIAGNOSTICS v_count = ROW_COUNT;
    RETURN v_count;
END;
$$;

REVOKE ALL ON FUNCTION hash_legacy_course_invitation_tokens() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION hash_legacy_course_invitation_tokens() TO aulalite;

SELECT hash_legacy_course_invitation_tokens();
