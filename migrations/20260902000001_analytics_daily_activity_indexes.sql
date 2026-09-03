-- Analytics dashboard: sargable per-day indexes for daily_activity.
--
-- db::analytics::daily_activity runs four correlated per-day count
-- subqueries with predicates of the shape
--   tenant_id = $1 AND <timestamp_col>::date = d::date
-- for every day of the requested window (30-90 iterations). The ::date cast
-- on the indexed column prevented any btree seek, so each day scanned every
-- tenant row in the table — cost grew as days × tenant_rows × 4 tables.
--
-- These expression indexes match the exact query expressions, turning each
-- per-day count into an index range scan. Semantics are unchanged: the
-- cast is the same one the query evaluates (server-default time zone, which
-- this deployment never overrides per session).

CREATE INDEX IF NOT EXISTS live_sessions_tenant_starts_day_idx
    ON live_sessions (tenant_id, (starts_at::date));

CREATE INDEX IF NOT EXISTS attendance_tenant_joined_day_idx
    ON attendance (tenant_id, (first_joined_at::date));

CREATE INDEX IF NOT EXISTS submissions_tenant_submitted_day_idx
    ON submissions (tenant_id, (submitted_at::date));

CREATE INDEX IF NOT EXISTS lesson_completions_tenant_day_idx
    ON lesson_completions (tenant_id, (completed_at::date));
