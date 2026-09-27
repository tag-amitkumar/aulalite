-- Live classes never auto-end.
--
-- Before this migration a live class was ended by a 60-second background sweep
-- once it passed `auto_end_at`, which `go_live` stamped as
-- `now() + duration_minutes + live_auto_end_grace_minutes` whenever the tenant
-- had `live_auto_end_enabled = true`. That column defaulted to TRUE, so every
-- tenant silently carried a hard maximum class duration, and there was no
-- routed endpoint to turn it off — `patch_live_end_policy` exists in the db
-- layer but is not reachable over HTTP.
--
-- `go_live` no longer stamps a deadline at all, so new sessions are already
-- safe. This migration handles the two things code alone cannot:
--   1. sessions that are live RIGHT NOW with a deadline already stamped, and
--   2. the column default, so the schema stops describing a policy that the
--      application no longer implements.
--
-- Non-destructive: it clears future deadlines and flips a boolean. No session,
-- recording, attendance or user data is removed, and no already-ended session
-- is reopened or altered.

-- 1. Stop the sweeps from ending any class that is currently in flight.
--    `sweep_auto_end` and `sweep_end_warnings` both match only on
--    `auto_end_at IS NOT NULL`, so clearing it makes them no-ops.
UPDATE live_sessions
   SET auto_end_at = NULL,
       end_warning_sent_at = NULL
 WHERE status <> 'ended'
   AND (auto_end_at IS NOT NULL OR end_warning_sent_at IS NOT NULL);

-- 2. New tenants must not be created carrying the old policy.
ALTER TABLE tenants
    ALTER COLUMN live_auto_end_enabled SET DEFAULT FALSE;

-- 3. Existing tenants adopt it too, so the stored policy matches behaviour.
UPDATE tenants
   SET live_auto_end_enabled = FALSE
 WHERE live_auto_end_enabled;

COMMENT ON COLUMN tenants.live_auto_end_enabled IS
    'Retained for schema compatibility. Live classes never auto-end: go_live '
    'always writes auto_end_at = NULL, so this column is no longer consulted.';
