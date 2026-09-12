-- Phase 5: offline exams + campus services (library, transport, hostel, inventory).
--
-- Greenfield ERP tables. All tenant-scoped under RLS exactly like `quizzes` /
-- `announcements`: every table carries `tenant_id REFERENCES tenants(id)` and a
-- `tenant_isolation` policy keyed on `app.tenant_id`, enforced under the
-- non-bypass `aulalite_app` role (see 20260517000020_app_role.sql).
--
-- Forward-reference columns (`academic_year_id`, `term_id`, `batch_id`,
-- `student_profile_id`, `staff_profile_id`, `room_id`, `campus_id`) are plain
-- UUIDs with NO foreign key: their home tables land in a later ERP phase.
-- They are indexed where they are query keys. Internal references (exam_id,
-- exam_paper_id, book_id, vehicle_id, route_id, block_id, item_id) DO carry
-- foreign keys with explicit ON DELETE behaviour.

-- ---------------------------------------------------------------------------
-- Exams
-- ---------------------------------------------------------------------------

CREATE TABLE exams (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    academic_year_id UUID,
    term_id UUID,
    name TEXT NOT NULL,
    starts_on DATE NOT NULL,
    ends_on DATE NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft','scheduled','ongoing','published','archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (starts_on <= ends_on)
);

CREATE INDEX exams_tenant_idx ON exams (tenant_id);
CREATE INDEX exams_tenant_status_idx ON exams (tenant_id, status);
CREATE INDEX exams_tenant_year_idx ON exams (tenant_id, academic_year_id)
    WHERE academic_year_id IS NOT NULL;

CREATE TABLE exam_papers (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    exam_id UUID NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    batch_id UUID,
    max_marks NUMERIC(12,2) NOT NULL CHECK (max_marks > 0),
    pass_marks NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (pass_marks >= 0),
    exam_on TIMESTAMPTZ NOT NULL,
    room_id UUID,
    syllabus JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (pass_marks <= max_marks)
);

CREATE INDEX exam_papers_tenant_idx ON exam_papers (tenant_id);
CREATE INDEX exam_papers_exam_idx ON exam_papers (exam_id, exam_on);
CREATE INDEX exam_papers_tenant_batch_idx ON exam_papers (tenant_id, batch_id)
    WHERE batch_id IS NOT NULL;

CREATE TABLE exam_marks (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    exam_paper_id UUID NOT NULL REFERENCES exam_papers(id) ON DELETE CASCADE,
    student_profile_id UUID NOT NULL,
    marks_obtained NUMERIC(12,2) CHECK (marks_obtained IS NULL OR marks_obtained >= 0),
    grade TEXT,
    is_absent BOOLEAN NOT NULL DEFAULT false,
    remarks TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, exam_paper_id, student_profile_id),
    -- An absent student carries no marks; a present student carries marks.
    CHECK (is_absent = false OR marks_obtained IS NULL)
);

CREATE INDEX exam_marks_tenant_idx ON exam_marks (tenant_id);
CREATE INDEX exam_marks_paper_idx ON exam_marks (exam_paper_id);
CREATE INDEX exam_marks_student_idx ON exam_marks (tenant_id, student_profile_id);

CREATE TABLE report_cards (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    exam_id UUID NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
    student_profile_id UUID NOT NULL,
    total_obtained NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (total_obtained >= 0),
    total_max NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (total_max >= 0),
    percentage NUMERIC(5,2) NOT NULL DEFAULT 0 CHECK (percentage >= 0 AND percentage <= 100),
    rank INTEGER CHECK (rank IS NULL OR rank > 0),
    result TEXT NOT NULL DEFAULT 'withheld'
        CHECK (result IN ('pass','fail','withheld')),
    published BOOLEAN NOT NULL DEFAULT false,
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, exam_id, student_profile_id)
);

CREATE INDEX report_cards_tenant_idx ON report_cards (tenant_id);
CREATE INDEX report_cards_exam_idx ON report_cards (exam_id, published);
CREATE INDEX report_cards_student_idx ON report_cards (tenant_id, student_profile_id);

-- ---------------------------------------------------------------------------
-- Library
-- ---------------------------------------------------------------------------

CREATE TABLE library_books (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    isbn TEXT,
    title TEXT NOT NULL,
    author TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT 'general',
    copies_total INTEGER NOT NULL CHECK (copies_total >= 0),
    copies_available INTEGER NOT NULL CHECK (copies_available >= 0),
    shelf TEXT NOT NULL DEFAULT '',
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (copies_available <= copies_total)
);

CREATE INDEX library_books_tenant_idx ON library_books (tenant_id);
CREATE INDEX library_books_tenant_title_idx ON library_books (tenant_id, title);
CREATE INDEX library_books_tenant_category_idx ON library_books (tenant_id, category);

CREATE TABLE library_loans (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    book_id UUID NOT NULL REFERENCES library_books(id) ON DELETE CASCADE,
    student_profile_id UUID,
    staff_profile_id UUID,
    issued_on DATE NOT NULL DEFAULT CURRENT_DATE,
    due_on DATE NOT NULL,
    returned_on DATE,
    fine NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (fine >= 0),
    status TEXT NOT NULL DEFAULT 'issued'
        CHECK (status IN ('issued','returned','overdue')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (student_profile_id IS NOT NULL OR staff_profile_id IS NOT NULL),
    CHECK (due_on >= issued_on),
    CHECK (returned_on IS NULL OR returned_on >= issued_on)
);

CREATE INDEX library_loans_tenant_idx ON library_loans (tenant_id);
CREATE INDEX library_loans_book_idx ON library_loans (book_id, status);
CREATE INDEX library_loans_student_idx ON library_loans (tenant_id, student_profile_id)
    WHERE student_profile_id IS NOT NULL;
CREATE INDEX library_loans_due_idx ON library_loans (tenant_id, due_on)
    WHERE status = 'issued';

-- ---------------------------------------------------------------------------
-- Transport
-- ---------------------------------------------------------------------------

CREATE TABLE vehicles (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    reg_no TEXT NOT NULL,
    driver_name TEXT NOT NULL DEFAULT '',
    driver_phone TEXT NOT NULL DEFAULT '',
    capacity INTEGER NOT NULL CHECK (capacity > 0),
    route_name TEXT NOT NULL DEFAULT '',
    gps_device_id TEXT,
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, reg_no)
);

CREATE INDEX vehicles_tenant_idx ON vehicles (tenant_id);

CREATE TABLE transport_routes (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL,
    stops JSONB NOT NULL DEFAULT '[]'::jsonb,
    vehicle_id UUID REFERENCES vehicles(id) ON DELETE SET NULL,
    fee_monthly NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (fee_monthly >= 0),
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX transport_routes_tenant_idx ON transport_routes (tenant_id);
CREATE INDEX transport_routes_vehicle_idx ON transport_routes (vehicle_id)
    WHERE vehicle_id IS NOT NULL;

-- Link table: composite PK (tenant_id, student_profile_id, route_id) doubles as
-- the per-student+route uniqueness guard. No surrogate id, per spec.
CREATE TABLE transport_assignments (
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    student_profile_id UUID NOT NULL,
    route_id UUID NOT NULL REFERENCES transport_routes(id) ON DELETE CASCADE,
    pickup_stop TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, student_profile_id, route_id)
);

CREATE INDEX transport_assignments_route_idx ON transport_assignments (route_id);
CREATE INDEX transport_assignments_student_idx
    ON transport_assignments (tenant_id, student_profile_id);

-- ---------------------------------------------------------------------------
-- Hostel
-- ---------------------------------------------------------------------------

CREATE TABLE hostel_blocks (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    campus_id UUID,
    name TEXT NOT NULL,
    warden TEXT NOT NULL DEFAULT '',
    capacity INTEGER NOT NULL CHECK (capacity >= 0),
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

CREATE INDEX hostel_blocks_tenant_idx ON hostel_blocks (tenant_id);

CREATE TABLE hostel_allocations (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    block_id UUID NOT NULL REFERENCES hostel_blocks(id) ON DELETE CASCADE,
    room_no TEXT NOT NULL,
    bed_no TEXT NOT NULL DEFAULT '',
    student_profile_id UUID NOT NULL,
    from_date DATE NOT NULL,
    to_date DATE,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active','vacated','reserved')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (to_date IS NULL OR to_date >= from_date)
);

CREATE INDEX hostel_allocations_tenant_idx ON hostel_allocations (tenant_id);
CREATE INDEX hostel_allocations_block_idx ON hostel_allocations (block_id, status);
-- One active occupant per bed, one active bed per student.
CREATE UNIQUE INDEX hostel_allocations_active_bed_uidx
    ON hostel_allocations (tenant_id, block_id, room_no, bed_no)
    WHERE status = 'active';
CREATE UNIQUE INDEX hostel_allocations_active_student_uidx
    ON hostel_allocations (tenant_id, student_profile_id)
    WHERE status = 'active';

-- ---------------------------------------------------------------------------
-- Inventory (immutable txn ledger + guarded stock counter)
-- ---------------------------------------------------------------------------

CREATE TABLE inventory_items (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    campus_id UUID,
    name TEXT NOT NULL,
    sku TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'general',
    qty_on_hand INTEGER NOT NULL DEFAULT 0 CHECK (qty_on_hand >= 0),
    reorder_level INTEGER NOT NULL DEFAULT 0 CHECK (reorder_level >= 0),
    unit_price NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (unit_price >= 0),
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, sku)
);

CREATE INDEX inventory_items_tenant_idx ON inventory_items (tenant_id);
CREATE INDEX inventory_items_tenant_category_idx ON inventory_items (tenant_id, category);
-- Low-stock scan: active items at/below their reorder level.
CREATE INDEX inventory_items_low_stock_idx ON inventory_items (tenant_id, qty_on_hand)
    WHERE active = true;

CREATE TABLE inventory_txns (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    item_id UUID NOT NULL REFERENCES inventory_items(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('in','out','adjust')),
    qty INTEGER NOT NULL CHECK (qty <> 0),
    ref_no TEXT,
    done_by UUID,
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX inventory_txns_tenant_idx ON inventory_txns (tenant_id);
CREATE INDEX inventory_txns_item_idx ON inventory_txns (item_id, created_at DESC);

-- ---------------------------------------------------------------------------
-- RLS: FORCE + tenant-isolation policies + app-role grants
-- ---------------------------------------------------------------------------

ALTER TABLE exams ENABLE ROW LEVEL SECURITY;
ALTER TABLE exams FORCE ROW LEVEL SECURITY;
ALTER TABLE exam_papers ENABLE ROW LEVEL SECURITY;
ALTER TABLE exam_papers FORCE ROW LEVEL SECURITY;
ALTER TABLE exam_marks ENABLE ROW LEVEL SECURITY;
ALTER TABLE exam_marks FORCE ROW LEVEL SECURITY;
ALTER TABLE report_cards ENABLE ROW LEVEL SECURITY;
ALTER TABLE report_cards FORCE ROW LEVEL SECURITY;
ALTER TABLE library_books ENABLE ROW LEVEL SECURITY;
ALTER TABLE library_books FORCE ROW LEVEL SECURITY;
ALTER TABLE library_loans ENABLE ROW LEVEL SECURITY;
ALTER TABLE library_loans FORCE ROW LEVEL SECURITY;
ALTER TABLE vehicles ENABLE ROW LEVEL SECURITY;
ALTER TABLE vehicles FORCE ROW LEVEL SECURITY;
ALTER TABLE transport_routes ENABLE ROW LEVEL SECURITY;
ALTER TABLE transport_routes FORCE ROW LEVEL SECURITY;
ALTER TABLE transport_assignments ENABLE ROW LEVEL SECURITY;
ALTER TABLE transport_assignments FORCE ROW LEVEL SECURITY;
ALTER TABLE hostel_blocks ENABLE ROW LEVEL SECURITY;
ALTER TABLE hostel_blocks FORCE ROW LEVEL SECURITY;
ALTER TABLE hostel_allocations ENABLE ROW LEVEL SECURITY;
ALTER TABLE hostel_allocations FORCE ROW LEVEL SECURITY;
ALTER TABLE inventory_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory_items FORCE ROW LEVEL SECURITY;
ALTER TABLE inventory_txns ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory_txns FORCE ROW LEVEL SECURITY;

CREATE POLICY tenant_isolation ON exams
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON exam_papers
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON exam_marks
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON report_cards
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON library_books
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON library_loans
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON vehicles
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON transport_routes
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON transport_assignments
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON hostel_blocks
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON hostel_allocations
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON inventory_items
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
CREATE POLICY tenant_isolation ON inventory_txns
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE, DELETE ON exams TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON exam_papers TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON exam_marks TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON report_cards TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON library_books TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON library_loans TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON vehicles TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON transport_routes TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON transport_assignments TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON hostel_blocks TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON hostel_allocations TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory_items TO aulalite_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory_txns TO aulalite_app;
