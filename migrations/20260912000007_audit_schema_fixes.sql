-- Production-audit schema fixes.
--
-- Forward-only: every statement here corrects a table that has already been
-- created (and, for most deployments, already applied) by an earlier migration,
-- so none of the originals are edited in place.

-- ---------------------------------------------------------------------------
-- 1) file_assets.linked_entity_type — allow 'live_session'.
--
-- handlers/uploads.rs accepts a (live_session, whiteboard) upload kind for
-- whiteboard image paste/drop, but the CHECK constraint was last extended in
-- 20260509000018 and never learned that value, so every whiteboard image upload
-- failed the insert with a 500. Re-state the full allowed list.
-- ---------------------------------------------------------------------------
ALTER TABLE file_assets
    DROP CONSTRAINT IF EXISTS file_assets_linked_entity_type_check;

ALTER TABLE file_assets
    ADD CONSTRAINT file_assets_linked_entity_type_check
    CHECK (linked_entity_type IS NULL
        OR linked_entity_type IN (
            'course',
            'lesson',
            'session_recording',
            'assignment_attachment',
            'submission_attachment',
            'live_session'
        ));

-- ---------------------------------------------------------------------------
-- 2) achievement_unlocks — make the primary key tenant-scoped.
--
-- 20260610000034 created PRIMARY KEY (user_id, achievement_id), omitting
-- tenant_id even though the table is tenant-scoped and RLS-isolated. A user who
-- belongs to two tenants could therefore unlock each badge exactly once
-- GLOBALLY: the second tenant's INSERT hit the conflict and was silently
-- dropped, and because RLS hides the other tenant's row the badge simply never
-- appeared.
--
-- This MUST ship together with the matching ON CONFLICT target in
-- db::gamification::award (changed in the same commit). Widening the key
-- without updating the ON CONFLICT clause would make every award fail with
-- 42P10 "no unique or exclusion constraint matching the ON CONFLICT
-- specification", which is worse than the bug being fixed.
--
-- No backfill is needed: tenant_id is already NOT NULL and populated.
-- ---------------------------------------------------------------------------
ALTER TABLE achievement_unlocks
    DROP CONSTRAINT achievement_unlocks_pkey;

ALTER TABLE achievement_unlocks
    ADD CONSTRAINT achievement_unlocks_pkey
    PRIMARY KEY (tenant_id, user_id, achievement_id);

-- ---------------------------------------------------------------------------
-- 3) Missing indexes.
--
-- (a) The notification feed pages on (user_id, created_at DESC) but only had
--     an index on (user_id, read_at) for the unread count, so every page load
--     scanned the user's whole notification history.
--
-- (b)-(d) Unindexed FK columns with ON DELETE CASCADE. Postgres does not index
--     the referencing side automatically, so each parent delete seq-scans the
--     child table: deleting one quiz question scanned every attempt answer, and
--     deleting a lesson scanned both student_notes and lesson_bookmarks.
-- ---------------------------------------------------------------------------
CREATE INDEX IF NOT EXISTS notifications_user_created_idx
    ON notifications (user_id, created_at DESC);

CREATE INDEX IF NOT EXISTS quiz_attempt_answers_question_idx
    ON quiz_attempt_answers (question_id);

CREATE INDEX IF NOT EXISTS student_notes_lesson_idx
    ON student_notes (lesson_id);

CREATE INDEX IF NOT EXISTS lesson_bookmarks_lesson_idx
    ON lesson_bookmarks (lesson_id);

-- ---------------------------------------------------------------------------
-- 4) device_tokens — scope the token uniqueness to the tenant.
--
-- 20260529000026 made `token` GLOBALLY unique so a re-registering device would
-- upsert in place. But the table is tenant-scoped under FORCE ROW LEVEL
-- SECURITY, so when a user who belongs to two tenants re-registers the same FCM
-- token under their second tenant, the conflicting row is invisible to the
-- policy: ON CONFLICT DO UPDATE cannot see the row it must update and the
-- unique violation escapes as a 500.
--
-- (tenant_id, token) is the correct grain — the same physical device legitimately
-- holds one registration per workspace. Relaxing a global unique to a composite
-- one cannot be violated by existing rows, so no backfill or dedup is needed.
--
-- Ships with the matching ON CONFLICT target in db::notifications.
-- ---------------------------------------------------------------------------
ALTER TABLE device_tokens
    DROP CONSTRAINT IF EXISTS device_tokens_token_key;

CREATE UNIQUE INDEX IF NOT EXISTS device_tokens_tenant_token_uidx
    ON device_tokens (tenant_id, token);

-- ---------------------------------------------------------------------------
-- 5) wa_outbox — support the dunning suppression probe.
--
-- run_dunning checks for a recent notice per (tenant, invoice, template) before
-- queueing another, which without this index seq-scans the whole outbox on
-- every dunning run.
-- ---------------------------------------------------------------------------
CREATE INDEX IF NOT EXISTS wa_outbox_dunning_recent_idx
    ON wa_outbox (tenant_id, related_id, template, created_at)
    WHERE event_kind = 'dunning';
