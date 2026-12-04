-- migrations/20261111000098_users_first_name.sql
--
-- The first name a user asked to be called by, shown on the dashboards
-- instead of their email address. Saved once through PATCH
-- /v1/me/preferences; sign-in (JIT provisioning) never writes it.
-- NULL = the user has not been asked yet.

ALTER TABLE users ADD COLUMN IF NOT EXISTS first_name TEXT;

ALTER TABLE users
    ADD CONSTRAINT users_first_name_chk CHECK (
        first_name IS NULL
        OR (char_length(first_name) BETWEEN 1 AND 40 AND first_name !~ '\s')
    );
