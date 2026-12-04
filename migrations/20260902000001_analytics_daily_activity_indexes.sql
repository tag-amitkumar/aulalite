-- Analytics dashboard: sargable per-day indexes for daily_activity.
--
-- db::analytics::daily_activity runs four correlated per-day count subqueries,
-- one per day of the requested window (30-90 iterations).
--
-- These MUST be plain btree indexes on the raw TIMESTAMPTZ columns, and the
-- query MUST use half-open ranges (`col >= d AND col < d + interval '1 day'`)
-- rather than `col::date = d::date`.
--
-- Why: casting TIMESTAMPTZ to DATE resolves to pg_catalog.date(timestamptz),
-- which is STABLE, not IMMUTABLE, because it reads the session TimeZone GUC.
-- Postgres therefore rejects any index over that expression with
--   ERROR: functions in index expression must be marked IMMUTABLE  (42P17)
-- and `IF NOT EXISTS` does not help, because the expression is parsed before
-- the existence check. An earlier revision of this migration created
-- `(tenant_id, (col::date))` expression indexes and so aborted the whole
-- migration chain at boot — both `sqlx::migrate!` in db::mod and `sqlx migrate
-- run` in CI. It never applied anywhere, which is why it is corrected in place
-- rather than patched forward.
--
-- The half-open range form is also strictly more correct: it buckets days by
-- the column's own value rather than by whatever TimeZone the session happens
-- to carry.

CREATE INDEX IF NOT EXISTS live_sessions_tenant_starts_idx
    ON live_sessions (tenant_id, starts_at);

-- Note: attendance already has (tenant_id, user_id, first_joined_at DESC,
-- session_id) from 20260716000070, but user_id sits between tenant_id and the
-- timestamp, so that index cannot serve a tenant+range scan. This one can.
CREATE INDEX IF NOT EXISTS attendance_tenant_joined_idx
    ON attendance (tenant_id, first_joined_at);

CREATE INDEX IF NOT EXISTS submissions_tenant_submitted_idx
    ON submissions (tenant_id, submitted_at);

CREATE INDEX IF NOT EXISTS lesson_completions_tenant_completed_idx
    ON lesson_completions (tenant_id, completed_at);
