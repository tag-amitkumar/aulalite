-- migrations/20260912000006_optimize_ops.sql
-- Phase F: optimization + ops intelligence — solver jobs (timetable / exam /
-- routes greedy stubs), teacher workload stats, substitute offers, GPS
-- telemetry + geofence events, demand forecasts, HR signals, and family
-- Q&A threads (stub RAG over circulars/invoices/attendance).
--
-- Every table is tenant-scoped (tenant_id REFERENCES tenants) with FORCE ROW
-- LEVEL SECURITY + a `tenant_isolation` policy mirroring the ERP foundation
-- (`tenant_id = current_setting('app.tenant_id', true)::uuid`), so the
-- non-bypass `aulalite_app` role only ever sees its own tenant's rows.
--
-- Cross-table notes (FK-less deferral precedent, same as 00004/00006/00007):
--   * `workload_stats.teacher` is a FK-LESS user UUID: workload rows are
--     derived data recomputed from `timetable_slots` and must survive a
--     teacher's removal without cascading deletes.
--   * `substitute_offers.slot` / `absent_teacher` / `candidate` are FK-LESS:
--     offers are re-computable rankings over `timetable_slots` and must not
--     pin (or be destroyed by) slot/teacher lifecycle changes.
--   * `gps_positions.vehicle` and `geofence_events.vehicle` are FK-LESS:
--     high-volume telemetry must never block or cascade vehicle deletion
--     (same precedent as `wa_outbox.related_id`).
--   * `demand_forecasts.item_ref` is a nullable FK-LESS UUID (points at an
--     inventory item / library book / canteen item depending on `item_kind`).
--   * `hr_signals.staff` is a FK-LESS staff_profile UUID with a per-tenant
--     UNIQUE so recompute is a single upsert per staff member.
--   * `family_threads.parent` REFERENCES users(id); `student_profile` is a
--     FK-LESS UUID (tolerant parent-ownership check happens in the handler
--     via parent_links + student_profiles, like handlers::parent).
--   * `solver_jobs.requested_by` REFERENCES users(id) (same precedent as
--     `bi_dashboards.created_by`).

-- ============================================================================
-- solver_jobs — runs of the greedy-stub solver (timetable / exam / routes)
-- ============================================================================

CREATE TABLE solver_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    kind TEXT NOT NULL CHECK (kind IN ('timetable', 'exam', 'routes')),
    -- Caller-supplied problem (entries / rooms / days / periods_per_day).
    input JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'running', 'done', 'failed')),
    -- Solver output: placements + unassigned list (NULL until done).
    solution JSONB,
    -- Fraction of entries placed (0..1); NULL while queued/running/failed.
    score NUMERIC CHECK (score IS NULL OR (score >= 0 AND score <= 1)),
    requested_by UUID NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX solver_jobs_tenant_idx ON solver_jobs (tenant_id);
CREATE INDEX solver_jobs_tenant_status_created_idx
    ON solver_jobs (tenant_id, status, created_at DESC);
CREATE INDEX solver_jobs_tenant_kind_idx ON solver_jobs (tenant_id, kind);

ALTER TABLE solver_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE solver_jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON solver_jobs
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON solver_jobs TO aulalite_app;

-- ============================================================================
-- workload_stats — per-teacher weekly load derived from timetable_slots
-- ============================================================================

CREATE TABLE workload_stats (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    -- FK-LESS user UUID (see header note).
    teacher UUID NOT NULL,
    -- Monday of the aggregated week.
    week_start DATE NOT NULL,
    periods INT NOT NULL CHECK (periods >= 0),
    back_to_back INT NOT NULL CHECK (back_to_back >= 0),
    load_index NUMERIC NOT NULL DEFAULT 0 CHECK (load_index >= 0),
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, teacher, week_start)
);

CREATE INDEX workload_stats_tenant_week_idx
    ON workload_stats (tenant_id, week_start, load_index DESC);

ALTER TABLE workload_stats ENABLE ROW LEVEL SECURITY;
ALTER TABLE workload_stats FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON workload_stats
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON workload_stats TO aulalite_app;

-- ============================================================================
-- substitute_offers — ranked free/same-subject candidates for an absent
-- teacher's slot (ranking recomputed by the handler on read)
-- ============================================================================

CREATE TABLE substitute_offers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    -- FK-LESS timetable_slots UUID (see header note).
    slot UUID NOT NULL,
    absent_teacher UUID NOT NULL,
    candidate UUID NOT NULL,
    score NUMERIC NOT NULL DEFAULT 0 CHECK (score >= 0),
    status TEXT NOT NULL DEFAULT 'proposed'
        CHECK (status IN ('proposed', 'accepted', 'declined', 'expired')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX substitute_offers_tenant_slot_idx
    ON substitute_offers (tenant_id, slot, status, score DESC);
CREATE INDEX substitute_offers_tenant_candidate_idx
    ON substitute_offers (tenant_id, candidate);

ALTER TABLE substitute_offers ENABLE ROW LEVEL SECURITY;
ALTER TABLE substitute_offers FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON substitute_offers
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON substitute_offers TO aulalite_app;

-- ============================================================================
-- gps_positions — vehicle telemetry samples (FK-less vehicle, see header)
-- ============================================================================

CREATE TABLE gps_positions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    vehicle UUID NOT NULL,
    lat NUMERIC(9, 6) NOT NULL CHECK (lat BETWEEN -90 AND 90),
    lon NUMERIC(9, 6) NOT NULL CHECK (lon BETWEEN -180 AND 180),
    speed INT NOT NULL DEFAULT 0 CHECK (speed >= 0 AND speed <= 400),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Hot path: latest position per vehicle
-- (SELECT DISTINCT ON (vehicle) ... ORDER BY vehicle, recorded_at DESC).
CREATE INDEX gps_positions_tenant_vehicle_time_idx
    ON gps_positions (tenant_id, vehicle, recorded_at DESC);

ALTER TABLE gps_positions ENABLE ROW LEVEL SECURITY;
ALTER TABLE gps_positions FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON gps_positions
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON gps_positions TO aulalite_app;

-- ============================================================================
-- geofence_events — derived fleet events (overspeed / geofence / boarding)
-- ============================================================================

CREATE TABLE geofence_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    vehicle UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('overspeed', 'geofence', 'boarding')),
    -- Event detail, e.g. {"speed": 96, "limit": 80} for overspeed.
    meta JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX geofence_events_tenant_created_idx
    ON geofence_events (tenant_id, created_at DESC);
CREATE INDEX geofence_events_tenant_vehicle_idx
    ON geofence_events (tenant_id, vehicle, created_at DESC);
CREATE INDEX geofence_events_tenant_kind_idx ON geofence_events (tenant_id, kind);

ALTER TABLE geofence_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE geofence_events FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON geofence_events
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON geofence_events TO aulalite_app;

-- ============================================================================
-- demand_forecasts — per-item forecast rows (moving-average rule stub now,
-- sarima_stub reserved for the real model later)
-- ============================================================================

CREATE TABLE demand_forecasts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    item_kind TEXT NOT NULL CHECK (item_kind IN ('inventory', 'library', 'canteen')),
    -- FK-LESS nullable UUID (see header note).
    item_ref UUID,
    -- Week the forecast applies to (Monday).
    period_start DATE NOT NULL,
    qty NUMERIC(14, 2) NOT NULL DEFAULT 0 CHECK (qty >= 0),
    method TEXT NOT NULL DEFAULT 'rule'
        CHECK (method IN ('rule', 'sarima_stub')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX demand_forecasts_tenant_item_period_idx
    ON demand_forecasts (tenant_id, item_kind, period_start DESC);
CREATE INDEX demand_forecasts_tenant_method_idx
    ON demand_forecasts (tenant_id, method);

ALTER TABLE demand_forecasts ENABLE ROW LEVEL SECURITY;
ALTER TABLE demand_forecasts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON demand_forecasts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON demand_forecasts TO aulalite_app;

-- ============================================================================
-- hr_signals — staff risk flags (leave spike / overload) from the recompute
-- stub; one upsert per (tenant, staff)
-- ============================================================================

CREATE TABLE hr_signals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    -- FK-LESS staff_profiles UUID (see header note); UNIQUE per tenant+staff
    -- so recompute is idempotent via ON CONFLICT.
    staff UUID NOT NULL,
    leave_spike BOOLEAN NOT NULL DEFAULT FALSE,
    overload BOOLEAN NOT NULL DEFAULT FALSE,
    note TEXT NOT NULL DEFAULT '' CHECK (char_length(note) <= 500),
    computed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, staff)
);

CREATE INDEX hr_signals_tenant_flags_idx
    ON hr_signals (tenant_id, leave_spike, overload);

ALTER TABLE hr_signals ENABLE ROW LEVEL SECURITY;
ALTER TABLE hr_signals FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON hr_signals
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON hr_signals TO aulalite_app;

-- ============================================================================
-- family_threads — parent Q&A conversation log (stub RAG answers are appended
-- as jsonb messages; last_inbound_at tracks the latest parent question)
-- ============================================================================

CREATE TABLE family_threads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    parent UUID NOT NULL REFERENCES users(id),
    -- FK-LESS student_profiles UUID (see header note).
    student_profile UUID NOT NULL,
    channel TEXT NOT NULL DEFAULT 'portal' CHECK (channel IN ('wa', 'portal')),
    -- Append-only message log: [{role, question, answer, citations, at}, ...].
    messages JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_inbound_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, parent, student_profile, channel)
);

CREATE INDEX family_threads_tenant_parent_idx
    ON family_threads (tenant_id, parent, last_inbound_at DESC);

ALTER TABLE family_threads ENABLE ROW LEVEL SECURITY;
ALTER TABLE family_threads FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON family_threads
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON family_threads TO aulalite_app;
