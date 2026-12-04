-- migrations/20260911000003_erp_finance.sql
--
-- Phase 3 ERP Finance: full fees/finance ledger with offline payments for big
-- orgs. DELIBERATELY distinct from the Stripe-subscription billing foundation
-- (20260529000024_billing.sql: plans / subscriptions / stripe_events plus the
-- checkout-intent tables). Nothing here touches those tables, and no route in
-- handlers/billing.rs or service in services/billing.rs is affected.
--
-- Nine tenant-scoped tables, all UUID PK + tenant_id FK + timestamps, FORCE RLS
-- with the Phase 1/2 ERP `tenant_isolation` policy
-- (tenant_id = current_setting('app.tenant_id', true)::uuid).
--
-- NOTE on references: the wider ERP model landed in earlier migrations of this
-- same expansion (00001 foundation: campuses / academic_years / programs /
-- batches; 00002 admissions: student_profiles), so the columns pointing at
-- those tables are REAL foreign keys below, mirroring the Phase 2 pattern
-- (SET NULL for nullable scope links, RESTRICT where ledger history must
-- survive). The only enforced FKs besides those are to tenants(id), users(id),
-- and tables created in this same file.
--
-- Migration order note: must run AFTER 20260911000001_erp_foundation and
-- 20260911000002_erp_admissions.

-- ---------------------------------------------------------------------------
-- fee_structures — one fee chart per (year / program / batch), e.g. "2026-27
-- B.Tech CSE Sem 1". Components hang off it; invoices snapshot it at issue.
-- ---------------------------------------------------------------------------
CREATE TABLE fee_structures (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    academic_year_id UUID REFERENCES academic_years(id) ON DELETE SET NULL,
    program_id UUID REFERENCES programs(id) ON DELETE SET NULL,
    batch_id UUID REFERENCES batches(id) ON DELETE SET NULL,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    currency TEXT NOT NULL DEFAULT 'INR' CHECK (currency ~ '^[A-Z]{3}$'),
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX fee_structures_tenant_idx ON fee_structures (tenant_id);
CREATE INDEX fee_structures_tenant_year_idx ON fee_structures (tenant_id, academic_year_id);

ALTER TABLE fee_structures ENABLE ROW LEVEL SECURITY;
ALTER TABLE fee_structures FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fee_structures
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON fee_structures TO aulalite_app;

-- ---------------------------------------------------------------------------
-- fee_components — line items of a structure: tuition / transport / hostel /
-- exam / late-fee / ... (name is intentionally open-ended, no CHECK enum).
-- ---------------------------------------------------------------------------
CREATE TABLE fee_components (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    fee_structure_id UUID NOT NULL REFERENCES fee_structures(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    amount NUMERIC(12,2) NOT NULL CHECK (amount >= 0),
    due_on DATE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    refundable BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX fee_components_tenant_idx ON fee_components (tenant_id);
CREATE INDEX fee_components_structure_idx ON fee_components (fee_structure_id);

ALTER TABLE fee_components ENABLE ROW LEVEL SECURITY;
ALTER TABLE fee_components FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fee_components
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON fee_components TO aulalite_app;

-- ---------------------------------------------------------------------------
-- fee_discounts — reusable concessions/scholarships applied at invoice time.
-- kind='percent' values are 0..100; kind='fixed' is a flat amount.
-- ---------------------------------------------------------------------------
CREATE TABLE fee_discounts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    kind TEXT NOT NULL CHECK (kind IN ('percent', 'fixed')),
    value NUMERIC(12,2) NOT NULL CHECK (value >= 0),
    scholarship BOOLEAN NOT NULL DEFAULT FALSE,
    criteria JSONB NOT NULL DEFAULT '{}',
    active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (kind <> 'percent' OR value <= 100)
);

CREATE INDEX fee_discounts_tenant_idx ON fee_discounts (tenant_id);

ALTER TABLE fee_discounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE fee_discounts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fee_discounts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON fee_discounts TO aulalite_app;

-- ---------------------------------------------------------------------------
-- invoices — per-student bill. invoice_no is unique per tenant (INV- prefix).
-- fee_structure_id is the idempotency key together with student_profile_id:
-- UNIQUE (tenant_id, student_profile_id, fee_structure_id) makes bulk
-- "generate" safely re-runnable (NULL structure ids never collide, so manual
-- invoices are unaffected). balance is a stored generated column so it can
-- never drift from payable - paid.
-- ---------------------------------------------------------------------------
CREATE TABLE invoices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    fee_structure_id UUID REFERENCES fee_structures(id) ON DELETE RESTRICT,
    invoice_no TEXT NOT NULL CHECK (invoice_no LIKE 'INV-%'),
    student_profile_id UUID NOT NULL REFERENCES student_profiles(id) ON DELETE RESTRICT,
    academic_year_id UUID REFERENCES academic_years(id) ON DELETE SET NULL,
    total NUMERIC(12,2) NOT NULL CHECK (total >= 0),
    discount_total NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (discount_total >= 0),
    tax_total NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (tax_total >= 0),
    payable NUMERIC(12,2) NOT NULL CHECK (payable >= 0),
    paid NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (paid >= 0),
    balance NUMERIC(12,2) GENERATED ALWAYS AS (payable - paid) STORED,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft','issued','partial','paid','overdue','cancelled','refunded')),
    due_on DATE,
    issued_at TIMESTAMPTZ,
    cancelled_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, invoice_no),
    UNIQUE (tenant_id, student_profile_id, fee_structure_id)
);

CREATE INDEX invoices_tenant_student_idx ON invoices (tenant_id, student_profile_id);
CREATE INDEX invoices_tenant_status_idx ON invoices (tenant_id, status);
CREATE INDEX invoices_tenant_due_idx ON invoices (tenant_id, due_on);
CREATE INDEX invoices_structure_idx ON invoices (fee_structure_id);

ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoices FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON invoices
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON invoices TO aulalite_app;

-- ---------------------------------------------------------------------------
-- invoice_lines — snapshot of the structure's components at issue time, so
-- later structure edits never rewrite history. discount is the per-line
-- concession already applied.
-- ---------------------------------------------------------------------------
CREATE TABLE invoice_lines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    invoice_id UUID NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    component_name TEXT NOT NULL CHECK (char_length(component_name) BETWEEN 1 AND 200),
    amount NUMERIC(12,2) NOT NULL CHECK (amount >= 0),
    discount NUMERIC(12,2) NOT NULL DEFAULT 0 CHECK (discount >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX invoice_lines_invoice_idx ON invoice_lines (invoice_id);
CREATE INDEX invoice_lines_tenant_idx ON invoice_lines (tenant_id);

ALTER TABLE invoice_lines ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoice_lines FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON invoice_lines
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON invoice_lines TO aulalite_app;

-- ---------------------------------------------------------------------------
-- invoice_discounts — which reusable discounts were applied to an invoice and
-- for how much (audit trail for concessions/scholarships).
-- ---------------------------------------------------------------------------
CREATE TABLE invoice_discounts (
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    invoice_id UUID NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    discount_id UUID NOT NULL REFERENCES fee_discounts(id) ON DELETE RESTRICT,
    amount NUMERIC(12,2) NOT NULL CHECK (amount >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (invoice_id, discount_id)
);

CREATE INDEX invoice_discounts_invoice_idx ON invoice_discounts (invoice_id);
CREATE INDEX invoice_discounts_tenant_idx ON invoice_discounts (tenant_id);

ALTER TABLE invoice_discounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoice_discounts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON invoice_discounts
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON invoice_discounts TO aulalite_app;

-- ---------------------------------------------------------------------------
-- payments — offline + online receipts against an invoice. receipt_no is
-- unique per tenant (RCP- prefix). Invoices are RESTRICTed while payments
-- exist: cancel/refund through the API, never DELETE.
-- ---------------------------------------------------------------------------
CREATE TABLE payments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    invoice_id UUID NOT NULL REFERENCES invoices(id) ON DELETE RESTRICT,
    receipt_no TEXT NOT NULL CHECK (receipt_no LIKE 'RCP-%'),
    amount NUMERIC(12,2) NOT NULL CHECK (amount > 0),
    method TEXT NOT NULL
        CHECK (method IN ('cash','cheque','upi','card','netbanking','stripe','adjustment')),
    reference TEXT,
    received_by UUID REFERENCES users(id),
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    status TEXT NOT NULL DEFAULT 'success'
        CHECK (status IN ('success','pending','failed','refunded')),
    metadata JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, receipt_no)
);

CREATE INDEX payments_invoice_idx ON payments (invoice_id);
CREATE INDEX payments_tenant_received_idx ON payments (tenant_id, received_at DESC);
CREATE INDEX payments_tenant_status_idx ON payments (tenant_id, status);

ALTER TABLE payments ENABLE ROW LEVEL SECURITY;
ALTER TABLE payments FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON payments
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON payments TO aulalite_app;

-- ---------------------------------------------------------------------------
-- refunds — approved money-back against a payment. The handler decrements the
-- parent invoice's paid total transactionally; payments are RESTRICTed while
-- refunds reference them.
-- ---------------------------------------------------------------------------
CREATE TABLE refunds (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    payment_id UUID NOT NULL REFERENCES payments(id) ON DELETE RESTRICT,
    amount NUMERIC(12,2) NOT NULL CHECK (amount > 0),
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 1000),
    approved_by UUID REFERENCES users(id),
    status TEXT NOT NULL DEFAULT 'approved'
        CHECK (status IN ('pending','approved','rejected','completed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX refunds_payment_idx ON refunds (payment_id);
CREATE INDEX refunds_tenant_idx ON refunds (tenant_id);

ALTER TABLE refunds ENABLE ROW LEVEL SECURITY;
ALTER TABLE refunds FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON refunds
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON refunds TO aulalite_app;

-- ---------------------------------------------------------------------------
-- expenses — outgoing money (salary / utilities / maintenance / ...). head is
-- open-ended; campus_id links the 00001 foundation campuses table.
-- ---------------------------------------------------------------------------
CREATE TABLE expenses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    campus_id UUID REFERENCES campuses(id) ON DELETE SET NULL,
    head TEXT NOT NULL CHECK (char_length(head) BETWEEN 1 AND 120),
    amount NUMERIC(12,2) NOT NULL CHECK (amount >= 0),
    spent_on DATE NOT NULL,
    vendor TEXT,
    bill_no TEXT,
    approved_by UUID REFERENCES users(id),
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX expenses_tenant_spent_idx ON expenses (tenant_id, spent_on DESC);
CREATE INDEX expenses_tenant_head_idx ON expenses (tenant_id, head);

ALTER TABLE expenses ENABLE ROW LEVEL SECURITY;
ALTER TABLE expenses FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON expenses
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON expenses TO aulalite_app;
