-- Live-class end-of-session control.
--
-- Before this, a live class was auto-ended by a hardcoded rule in
-- db::live_sessions::sweep_auto_end:
--
--     actual_started_at + (duration_minutes + 30) * interval '1 minute' < now()
--
-- Three problems with that, all of which bit real classes:
--   1. The 30-minute grace was not configurable by anyone.
--   2. A teacher who was mid-sentence at the cutoff had no way to extend; the
--      room simply closed under them.
--   3. Nobody — teacher or student — was warned it was about to happen.
--
-- This migration moves the deadline into a column the application can read,
-- extend and reason about, and adds the per-tenant policy that seeds it.

-- ---------------------------------------------------------------------------
-- Per-tenant policy
-- ---------------------------------------------------------------------------
-- Defaults preserve today's behaviour exactly: auto-end on, 30-minute grace.
ALTER TABLE tenants
    ADD COLUMN IF NOT EXISTS live_auto_end_enabled BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE tenants
    ADD COLUMN IF NOT EXISTS live_auto_end_grace_minutes INTEGER NOT NULL DEFAULT 30;

ALTER TABLE tenants
    ADD COLUMN IF NOT EXISTS live_end_warning_minutes INTEGER NOT NULL DEFAULT 5;

ALTER TABLE tenants
    DROP CONSTRAINT IF EXISTS tenants_live_auto_end_grace_minutes_check;
ALTER TABLE tenants
    ADD CONSTRAINT tenants_live_auto_end_grace_minutes_check
    CHECK (live_auto_end_grace_minutes BETWEEN 0 AND 480);

-- 0 disables the warning. It must stay below the grace window, or the warning
-- would have to fire before the class is even scheduled to finish.
ALTER TABLE tenants
    DROP CONSTRAINT IF EXISTS tenants_live_end_warning_minutes_check;
ALTER TABLE tenants
    ADD CONSTRAINT tenants_live_end_warning_minutes_check
    CHECK (live_end_warning_minutes BETWEEN 0 AND 60);

-- ---------------------------------------------------------------------------
-- Per-session deadline
-- ---------------------------------------------------------------------------
-- `auto_end_at` is the single authoritative moment the sweep acts on. It is
-- stamped at go-live from the tenant policy and pushed forward by
-- POST /v1/sessions/{id}/extend. NULL means "never auto-end this session"
-- (tenant policy disabled at go-live), which the sweep must honour.
ALTER TABLE live_sessions
    ADD COLUMN IF NOT EXISTS auto_end_at TIMESTAMPTZ;

-- Total minutes added by teachers, for audit and for capping runaway extends.
ALTER TABLE live_sessions
    ADD COLUMN IF NOT EXISTS extended_minutes INTEGER NOT NULL DEFAULT 0;

ALTER TABLE live_sessions
    DROP CONSTRAINT IF EXISTS live_sessions_extended_minutes_check;
ALTER TABLE live_sessions
    ADD CONSTRAINT live_sessions_extended_minutes_check
    CHECK (extended_minutes BETWEEN 0 AND 480);

-- Set once when the "ending soon" warning has been broadcast, so the 60-second
-- sweep announces it exactly once instead of every tick inside the window.
-- Cleared whenever a teacher extends, so the next approach warns again.
ALTER TABLE live_sessions
    ADD COLUMN IF NOT EXISTS end_warning_sent_at TIMESTAMPTZ;

-- Backfill sessions that are live RIGHT NOW so the new sweep predicate does not
-- silently adopt them as "never ends". Mirrors the old hardcoded rule exactly.
UPDATE live_sessions
   SET auto_end_at = actual_started_at + (duration_minutes + 30) * interval '1 minute'
 WHERE status = 'live'
   AND actual_started_at IS NOT NULL
   AND auto_end_at IS NULL;

-- The sweep runs every 60s across all tenants and filters on
-- (status, auto_end_at); this keeps it an index scan rather than a seq scan of
-- every session ever held.
CREATE INDEX IF NOT EXISTS live_sessions_auto_end_idx
    ON live_sessions (auto_end_at)
    WHERE status = 'live';
