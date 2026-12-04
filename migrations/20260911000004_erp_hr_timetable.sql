-- migrations/20260911000004_erp_hr_timetable.sql
-- Phase 4 ERP expansion: HR (staff profiles, leave types, leaves, staff
-- attendance) + timetable/facilities (rooms, timetable slots, room bookings).
--
-- Tenant-scoped under RLS exactly like `announcements`
-- (policy keys solely on app.tenant_id), enforced under the non-bypass
-- `aulalite_app` role (see 20260517000020_app_role.sql).
--
-- NOTE on cross-phase references: this repo has no `campuses`, `batches`,
-- `academic_years`, or `terms` tables yet, so `campus_id`, `batch_id`,
-- `academic_year_id`, and `term_id` are plain nullable UUIDs (no FK) until
-- the campus/batch ERP phase lands and can add the constraints. `course_id`
-- references the existing `courses(id)`; `teacher_id`/`booked_by`/
-- `decided_by`/`marked_by` reference `users(id)`.
--
-- Room double-booking is enforced in the handler (app-level overlap check +
-- the indexes below), not via an EXCLUDE constraint, so this migration needs
-- no extra extensions (btree_gist).

-- ============================================================================
-- HR: staff_profiles
-- ============================================================================

CREATE TABLE staff_profiles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    employee_code TEXT NOT NULL,
    designation TEXT NOT NULL,
    department TEXT NOT NULL,
    campus_id UUID,
    joining_date DATE NOT NULL DEFAULT CURRENT_DATE,
    employment_type TEXT NOT NULL DEFAULT 'full_time'
        CHECK (employment_type IN ('full_time', 'part_time', 'contract', 'visiting')),
    salary_monthly NUMERIC(12, 2) CHECK (salary_monthly IS NULL OR salary_monthly >= 0),
    bank JSONB NOT NULL DEFAULT '{}'::jsonb,
    qualifications JSONB NOT NULL DEFAULT '[]'::jsonb,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'on_leave', 'exited')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, user_id),
    UNIQUE (tenant_id, employee_code)
);

CREATE INDEX staff_profiles_tenant_idx ON staff_profiles (tenant_id);
CREATE INDEX staff_profiles_tenant_status_idx ON staff_profiles (tenant_id, status);
CREATE INDEX staff_profiles_tenant_dept_idx ON staff_profiles (tenant_id, department);

ALTER TABLE staff_profiles ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_profiles FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_profiles
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON staff_profiles TO aulalite_app;

-- ============================================================================
-- HR: staff_leave_types (CL/SL/EL catalogue per tenant)
-- ============================================================================

CREATE TABLE staff_leave_types (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL,
    days_per_year INT NOT NULL CHECK (days_per_year > 0 AND days_per_year <= 365),
    carry_forward BOOLEAN NOT NULL DEFAULT false,
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX staff_leave_types_tenant_idx ON staff_leave_types (tenant_id);

ALTER TABLE staff_leave_types ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_leave_types FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_leave_types
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON staff_leave_types TO aulalite_app;

-- ============================================================================
-- HR: staff_leaves (applications + decisions)
-- ============================================================================

CREATE TABLE staff_leaves (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    staff_profile_id UUID NOT NULL REFERENCES staff_profiles(id) ON DELETE CASCADE,
    leave_type_id UUID NOT NULL REFERENCES staff_leave_types(id) ON DELETE RESTRICT,
    starts_on DATE NOT NULL,
    ends_on DATE NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'rejected', 'cancelled')),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (ends_on >= starts_on)
);

CREATE INDEX staff_leaves_tenant_idx ON staff_leaves (tenant_id);
CREATE INDEX staff_leaves_profile_idx ON staff_leaves (staff_profile_id, starts_on);
CREATE INDEX staff_leaves_tenant_status_idx ON staff_leaves (tenant_id, status);

ALTER TABLE staff_leaves ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_leaves FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_leaves
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON staff_leaves TO aulalite_app;

-- ============================================================================
-- HR: staff_attendance (one row per staff per day)
-- ============================================================================

CREATE TABLE staff_attendance (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    staff_profile_id UUID NOT NULL REFERENCES staff_profiles(id) ON DELETE CASCADE,
    marked_on DATE NOT NULL,
    status TEXT NOT NULL
        CHECK (status IN ('present', 'absent', 'half_day', 'on_leave', 'holiday')),
    marked_by UUID REFERENCES users(id),
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, staff_profile_id, marked_on)
);

CREATE INDEX staff_attendance_tenant_day_idx ON staff_attendance (tenant_id, marked_on);
CREATE INDEX staff_attendance_profile_idx ON staff_attendance (staff_profile_id, marked_on DESC);

ALTER TABLE staff_attendance ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_attendance FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_attendance
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON staff_attendance TO aulalite_app;

-- ============================================================================
-- Facilities: rooms
-- ============================================================================

CREATE TABLE rooms (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    campus_id UUID,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    code TEXT NOT NULL CHECK (char_length(code) BETWEEN 1 AND 50),
    capacity INT NOT NULL CHECK (capacity > 0 AND capacity <= 100000),
    kind TEXT NOT NULL DEFAULT 'classroom'
        CHECK (kind IN ('classroom', 'lab', 'auditorium', 'sports')),
    facilities JSONB NOT NULL DEFAULT '{}'::jsonb,
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, code)
);

CREATE INDEX rooms_tenant_idx ON rooms (tenant_id);
CREATE INDEX rooms_tenant_active_idx ON rooms (tenant_id, active);

ALTER TABLE rooms ENABLE ROW LEVEL SECURITY;
ALTER TABLE rooms FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON rooms
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON rooms TO aulalite_app;

-- ============================================================================
-- Timetable: timetable_slots (weekly recurring slots)
-- ============================================================================

CREATE TABLE timetable_slots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    batch_id UUID NOT NULL,
    academic_year_id UUID,
    term_id UUID,
    day_of_week SMALLINT NOT NULL CHECK (day_of_week BETWEEN 0 AND 6),
    starts_at TIME NOT NULL,
    ends_at TIME NOT NULL,
    course_id UUID REFERENCES courses(id) ON DELETE SET NULL,
    subject TEXT,
    teacher_id UUID REFERENCES users(id) ON DELETE SET NULL,
    room_id UUID REFERENCES rooms(id) ON DELETE SET NULL,
    valid_from DATE NOT NULL DEFAULT CURRENT_DATE,
    valid_to DATE,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (ends_at > starts_at),
    CHECK (valid_to IS NULL OR valid_to >= valid_from)
);

CREATE INDEX timetable_slots_tenant_idx ON timetable_slots (tenant_id);
CREATE INDEX timetable_slots_batch_day_idx
    ON timetable_slots (tenant_id, batch_id, day_of_week, status);
CREATE INDEX timetable_slots_teacher_day_idx
    ON timetable_slots (tenant_id, teacher_id, day_of_week, status);
CREATE INDEX timetable_slots_room_day_idx
    ON timetable_slots (tenant_id, room_id, day_of_week, status);

ALTER TABLE timetable_slots ENABLE ROW LEVEL SECURITY;
ALTER TABLE timetable_slots FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON timetable_slots
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON timetable_slots TO aulalite_app;

-- ============================================================================
-- Facilities: room_bookings (one-off reservations; overlap checked in app)
-- ============================================================================

CREATE TABLE room_bookings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    room_id UUID NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    booked_by UUID NOT NULL REFERENCES users(id),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 300),
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'booked'
        CHECK (status IN ('booked', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (ends_at > starts_at)
);

CREATE INDEX room_bookings_tenant_idx ON room_bookings (tenant_id);
-- Supports the app-level overlap probe:
-- WHERE room_id = $1 AND status = 'booked'
--   AND starts_at < $3 AND ends_at > $2
CREATE INDEX room_bookings_room_window_idx
    ON room_bookings (room_id, status, starts_at, ends_at);

ALTER TABLE room_bookings ENABLE ROW LEVEL SECURITY;
ALTER TABLE room_bookings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON room_bookings
    USING (tenant_id::text = current_setting('app.tenant_id', true));
GRANT SELECT, INSERT, UPDATE, DELETE ON room_bookings TO aulalite_app;
