-- migrations/20260911000008_erp_review_fixes.sql
-- Phase 8 ERP review fixes: forward-only, idempotent hardening follow-up to
-- 01-07. Must run AFTER 20260911000001..00007.
--
-- Scope (review findings):
--   1. pgcrypto extension (also added to 20260503000001_extensions.sql).
--   2. Normalize 00004 RLS ::text -> ::uuid for the 7 tables in
--      20260911000004_erp_hr_timetable.sql.
--   3. Missing FK-side indexes.
--   4. List-filter indexes.
--   5. terms one-current-per-year partial unique.
--   6. invoices balance guard CHECK (paid <= payable).
--   7. Number-format regex CHECKs (INV-/RCP-/GRV-).
--   8. Tenant ON DELETE divergence documented (no FK alters).
--
-- Tenant ON DELETE matrix (known divergence — do NOT alter existing FKs here;
-- would require ACCESS EXCLUSIVE rewrites/locks, needs product decision):
--   * 01 foundation (20260911000001): tenant_id REFERENCES tenants(id)
--     ON DELETE RESTRICT — campuses/academic_years/terms/programs/batches/
--     batch_enrollments.
--   * 02 admissions (20260911000002): tenant_id REFERENCES tenants(id)
--     ON DELETE CASCADE — admission_leads/lead_followups/applications/
--     student_profiles/student_documents/tc_certificates.
--   * 03 finance (20260911000003), 04 hr/timetable (20260911000004),
--     05 exams/campus (20260911000005), 06 comms/governance
--     (20260911000006): bare tenant_id REFERENCES tenants(id) with NO
--     explicit action => default NO ACTION (parent delete blocked while
--     children exist; NOT CASCADE, NOT RESTRICT).
--   Tenant delete therefore behaves differently per phase; unifying it is a
--   follow-up requiring a maintenance window, NOT part of this file.
--
-- Student-profile ON DELETE divergence (decision needed — left as-is here):
--   * invoices.student_profile_id ON DELETE RESTRICT (03 finance: ledger
--     history must survive) vs student_documents/tc_certificates (02) and
--     07-hardened operational rows (exam_marks/report_cards/library_loans/
--     transport_assignments/hostel_allocations/ptm_bookings/...) ON DELETE
--     CASCADE. Deleting a profile is blocked while invoices exist but
--     cascades elsewhere — product must pick one rule (e.g. RESTRICT
--     everywhere + explicit purge flow) before any ALTER.
--
-- Safety / idempotency:
--   * Forward-only: no DOWNGRADE path.
--   * Every section is re-runnable: CREATE EXTENSION/INDEX IF NOT EXISTS,
--     DO-guards on pg_constraint + information_schema (same pattern as 07),
--     DROP POLICY IF EXISTS + CREATE POLICY wrapped in DO (policies have no
--     IF NOT EXISTS).
--   * New CHECKs use NOT VALID + VALIDATE to avoid a full-table scan on ADD;
--     VALIDATE takes SHARE UPDATE EXCLUSIVE (allows reads/writes, blocks
--     DDL on that table). CORRECTION to any "ADD never blocks writes"
--     reading: sqlx migrate runs this WHOLE FILE in a single transaction,
--     so each VALIDATE lock and each plain CREATE INDEX SHARE lock is held
--     to end-of-file/commit, not released per statement. ADD CONSTRAINT
--     ... NOT VALID itself still needs a brief SHARE ROW EXCLUSIVE. On a
--     populated/heavily-written DB run this in a low-traffic window; on
--     empty/fresh DBs the window is negligible. Plain CREATE INDEX is used
--     (CONCURRENTLY cannot run inside a tx block); acceptable for these
--     new/small ERP tables but expect a short write-pause on large ones.
--     If legacy rows violate, VALIDATE fails loudly and aborts the whole
--     single-tx file (rolls back to 07) — clean data, re-run; idempotent
--     guards skip what already validated.
--   * Populated-DB pre-flight (run BEFORE migrate; every query must return 0,
--     else clean data first or VALIDATE will abort the file):
--     -- SELECT count(*) FROM invoices WHERE paid > payable;
--     -- SELECT count(*) FROM invoices WHERE invoice_no !~ '^INV-';
--     -- SELECT count(*) FROM payments WHERE receipt_no !~ '^RCP-';
--     -- SELECT count(*) FROM grievances WHERE ticket_no !~ '^GRV-';
--   * GRANTs unchanged: new indexes need no grants; new CHECKs/FKs need no
--     privilege change; RLS policy rewrites keep existing table GRANTs to
--     aulalite_app intact.
--
-- Ordering: must run AFTER 01-07 (references campuses/batches/academic_years/
-- terms from 01, student_profiles from 02, rooms/staff_profiles from 04).

-- ---------------------------------------------------------------------------
-- 1. pgcrypto (also in 20260503000001_extensions.sql for fresh DBs)
-- ---------------------------------------------------------------------------
CREATE EXTENSION IF NOT EXISTS pgcrypto;

-- ---------------------------------------------------------------------------
-- 2. Normalize 00004 RLS ::text -> ::uuid
-- 00004 used `tenant_id::text = current_setting('app.tenant_id', true)` while
-- 01/02/03/05/06 use `tenant_id = current_setting(..., true)::uuid`. The
-- ::text form defeats uuid index usage and diverges from the canonical
-- pattern, so drop + recreate each of the 7 policies to the ::uuid form.
-- Wrapped in DO (CREATE POLICY has no IF NOT EXISTS); duplicate_object guard
-- covers races. Re-runnable: DROP IF EXISTS then CREATE.
-- ---------------------------------------------------------------------------

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON staff_profiles;
  CREATE POLICY tenant_isolation ON staff_profiles
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON staff_leave_types;
  CREATE POLICY tenant_isolation ON staff_leave_types
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON staff_leaves;
  CREATE POLICY tenant_isolation ON staff_leaves
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON staff_attendance;
  CREATE POLICY tenant_isolation ON staff_attendance
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON rooms;
  CREATE POLICY tenant_isolation ON rooms
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON timetable_slots;
  CREATE POLICY tenant_isolation ON timetable_slots
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

DO $$
BEGIN
  DROP POLICY IF EXISTS tenant_isolation ON room_bookings;
  CREATE POLICY tenant_isolation ON room_bookings
    USING (tenant_id = current_setting('app.tenant_id', true)::uuid);
EXCEPTION WHEN duplicate_object THEN NULL;
END $$;

-- ---------------------------------------------------------------------------
-- 3. Missing FK-side indexes (CREATE INDEX IF NOT EXISTS; information_schema
-- guard before creating, 07 pattern). Indexes need no GRANTs.
-- ---------------------------------------------------------------------------

-- invoice_discounts(discount_id) -> fee_discounts(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'invoice_discounts' AND column_name = 'discount_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS invoice_discounts_discount_idx ON invoice_discounts (discount_id);
  END IF;
END $$;

-- staff_leaves(leave_type_id) -> staff_leave_types(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'staff_leaves' AND column_name = 'leave_type_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS staff_leaves_leave_type_idx ON staff_leaves (leave_type_id);
  END IF;
END $$;

-- batches(class_teacher_id) -> users(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'batches' AND column_name = 'class_teacher_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS batches_class_teacher_idx ON batches (class_teacher_id) WHERE class_teacher_id IS NOT NULL;
  END IF;
END $$;

-- applications(program_id) -> programs(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'applications' AND column_name = 'program_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS applications_tenant_program_idx ON applications (tenant_id, program_id);
  END IF;
END $$;

-- applications(batch_id) -> batches(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'applications' AND column_name = 'batch_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS applications_tenant_batch_idx ON applications (tenant_id, batch_id) WHERE batch_id IS NOT NULL;
  END IF;
END $$;

-- student_profiles(program_id) -> programs(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'student_profiles' AND column_name = 'program_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS student_profiles_tenant_program_idx ON student_profiles (tenant_id, program_id);
  END IF;
END $$;

-- fee_structures(program_id) -> programs(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'fee_structures' AND column_name = 'program_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS fee_structures_tenant_program_idx ON fee_structures (tenant_id, program_id) WHERE program_id IS NOT NULL;
  END IF;
END $$;

-- fee_structures(batch_id) -> batches(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'fee_structures' AND column_name = 'batch_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS fee_structures_tenant_batch_idx ON fee_structures (tenant_id, batch_id) WHERE batch_id IS NOT NULL;
  END IF;
END $$;

-- invoices(academic_year_id) -> academic_years(id); also serves the
-- (tenant_id, academic_year_id) list-filter path.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'invoices' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS invoices_tenant_year_idx ON invoices (tenant_id, academic_year_id) WHERE academic_year_id IS NOT NULL;
  END IF;
END $$;

-- timetable_slots(course_id) -> courses(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'timetable_slots' AND column_name = 'course_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS timetable_slots_tenant_course_idx ON timetable_slots (tenant_id, course_id) WHERE course_id IS NOT NULL;
  END IF;
END $$;

-- exam_papers(room_id) -> rooms(id); only if column exists (07 pattern).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exam_papers' AND column_name = 'room_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS exam_papers_tenant_room_idx ON exam_papers (tenant_id, room_id) WHERE room_id IS NOT NULL;
  END IF;
END $$;

-- library_loans(staff_profile_id) -> staff_profiles(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'library_loans' AND column_name = 'staff_profile_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS library_loans_tenant_staff_idx ON library_loans (tenant_id, staff_profile_id) WHERE staff_profile_id IS NOT NULL;
  END IF;
END $$;

-- hostel_blocks(campus_id) -> campuses(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'hostel_blocks' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS hostel_blocks_tenant_campus_idx ON hostel_blocks (tenant_id, campus_id) WHERE campus_id IS NOT NULL;
  END IF;
END $$;

-- inventory_items(campus_id) -> campuses(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'inventory_items' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS inventory_items_tenant_campus_idx ON inventory_items (tenant_id, campus_id) WHERE campus_id IS NOT NULL;
  END IF;
END $$;

-- compliance_reports(academic_year_id) -> academic_years(id); also serves the
-- (tenant_id, academic_year_id) list-filter path.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'compliance_reports' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS compliance_reports_tenant_year_idx ON compliance_reports (tenant_id, academic_year_id) WHERE academic_year_id IS NOT NULL;
  END IF;
END $$;

-- grievance_comments(author_id) -> users(id)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'grievance_comments' AND column_name = 'author_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS grievance_comments_tenant_author_idx ON grievance_comments (tenant_id, author_id);
  END IF;
END $$;

-- transport_assignments(student_profile_id) -> student_profiles(id).
-- A composite (tenant_id, student_profile_id) index already exists from 05;
-- this single-column FK-side index makes the join/validate path explicit and
-- is a no-op if re-run (IF NOT EXISTS).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'transport_assignments' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS transport_assignments_student_only_idx ON transport_assignments (student_profile_id);
  END IF;
END $$;

-- ptm_bookings(tenant_id, student_profile_id) -> student_profiles(id) (07 adds
-- the FK NOT VALID + VALIDATE; this is its list/filter companion).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'ptm_bookings' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS ptm_bookings_tenant_student_idx ON ptm_bookings (tenant_id, student_profile_id);
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- 4. List-filter indexes (tenant-scoped hot paths; IF NOT EXISTS + column
-- guards; indexes need no GRANTs).
-- ---------------------------------------------------------------------------

-- (tenant_id, active) on batches (missing in 01)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'batches' AND column_name = 'active'
  ) THEN
    CREATE INDEX IF NOT EXISTS batches_tenant_active_idx ON batches (tenant_id, active);
  END IF;
END $$;

-- (tenant_id, active) on fee_structures (missing in 03)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'fee_structures' AND column_name = 'active'
  ) THEN
    CREATE INDEX IF NOT EXISTS fee_structures_tenant_active_idx ON fee_structures (tenant_id, active);
  END IF;
END $$;

-- (tenant_id, status) on refunds (03 only had payment + tenant single-col)
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'refunds' AND column_name = 'status'
  ) THEN
    CREATE INDEX IF NOT EXISTS refunds_tenant_status_idx ON refunds (tenant_id, status);
  END IF;
END $$;

-- (tenant_id, sla_due_on) partial on grievances for the open-SLA queue.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'grievances' AND column_name = 'sla_due_on'
  ) THEN
    CREATE INDEX IF NOT EXISTS grievances_tenant_sla_idx ON grievances (tenant_id, sla_due_on) WHERE status NOT IN ('resolved', 'closed');
  END IF;
END $$;

-- (tenant_id, academic_year_id) where useful and still missing: timetable_slots
-- (invoices + compliance_reports covered in section 3; admission_leads /
-- applications / student_profiles / fee_structures / exams / terms already
-- carry one from their own migrations).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'timetable_slots' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    CREATE INDEX IF NOT EXISTS timetable_slots_tenant_year_idx ON timetable_slots (tenant_id, academic_year_id) WHERE academic_year_id IS NOT NULL;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- 5. terms one-current-per-year (mirrors academic_years_one_current_per_tenant
-- in 01, but scoped to the year: at most one is_current term per year).
-- ---------------------------------------------------------------------------
CREATE UNIQUE INDEX IF NOT EXISTS terms_one_current_per_year ON terms (academic_year_id) WHERE is_current;

-- ---------------------------------------------------------------------------
-- 6. invoices balance guard CHECK (paid <= payable). balance is already a
-- stored generated column (payable - paid); this CHECK makes over-payment
-- impossible at the DB layer. NOT VALID + VALIDATE so the ADD takes no full
-- scan; VALIDATE fails loudly if legacy rows violate (clean data, re-run).
-- CHECKs need no grant change. Idempotent via pg_constraint guard.
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_invoices_paid_lte_payable') THEN
    ALTER TABLE invoices ADD CONSTRAINT chk_invoices_paid_lte_payable CHECK (paid <= payable) NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_invoices_paid_lte_payable' AND NOT convalidated) THEN
    ALTER TABLE invoices VALIDATE CONSTRAINT chk_invoices_paid_lte_payable;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- 7. Number-format regex CHECKs (NOT VALID + VALIDATE each; skip if exists).
-- 03 already has LIKE 'INV-%' / LIKE 'RCP-%' prefix guards; these regexes
-- harden the same prefixes at the DB layer, and 06 grievances.ticket_no had
-- no format guard at all (only length 1..32). CHECKs need no grant change.
-- ---------------------------------------------------------------------------

-- invoices.invoice_no ^INV-
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_invoices_no_format') THEN
    ALTER TABLE invoices ADD CONSTRAINT chk_invoices_no_format CHECK (invoice_no ~ '^INV-') NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_invoices_no_format' AND NOT convalidated) THEN
    ALTER TABLE invoices VALIDATE CONSTRAINT chk_invoices_no_format;
  END IF;
END $$;

-- payments.receipt_no ^RCP-
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_payments_receipt_format') THEN
    ALTER TABLE payments ADD CONSTRAINT chk_payments_receipt_format CHECK (receipt_no ~ '^RCP-') NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_payments_receipt_format' AND NOT convalidated) THEN
    ALTER TABLE payments VALIDATE CONSTRAINT chk_payments_receipt_format;
  END IF;
END $$;

-- grievances.ticket_no ^GRV-
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_grievances_ticket_format') THEN
    ALTER TABLE grievances ADD CONSTRAINT chk_grievances_ticket_format CHECK (ticket_no ~ '^GRV-') NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_grievances_ticket_format' AND NOT convalidated) THEN
    ALTER TABLE grievances VALIDATE CONSTRAINT chk_grievances_ticket_format;
  END IF;
END $$;
