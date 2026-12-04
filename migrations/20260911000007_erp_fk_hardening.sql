-- migrations/20260911000007_erp_fk_hardening.sql
-- Phase 7 ERP hardening: add real FKs for the UUID columns left FK-less in
-- phases 4/5/6 because their home tables did not exist at authoring time.
--
-- Deferred in:
--   * 20260911000004_erp_hr_timetable.sql: staff_profiles.campus_id,
--     rooms.campus_id, timetable_slots.batch_id / academic_year_id / term_id
--     (header NOTE: no campuses/batches/academic_years/terms tables yet).
--   * 20260911000005_erp_exams_campus.sql: exams.academic_year_id / term_id,
--     exam_papers.batch_id / room_id, exam_marks.student_profile_id,
--     report_cards.student_profile_id, library_loans.student_profile_id /
--     staff_profile_id, transport_assignments.student_profile_id,
--     hostel_blocks.campus_id, hostel_allocations.student_profile_id,
--     inventory_items.campus_id (header NOTE: forward-reference plain UUIDs).
--   * 20260911000006_erp_comms_governance.sql: ptm_bookings.student_profile_id,
--     document_vault.student_profile_id (header NOTE: no student_profiles yet).
--     ptm_slots.batch_id and compliance_reports.academic_year_id already carry
--     real FKs — their blocks below no-op via the existence guard.
--
-- Safety:
--   * Each FK is added `NOT VALID` (no full table scan / rewrite lock on the
--     referencing side) then `VALIDATE CONSTRAINT` in a second step, which
--     takes only SHARE UPDATE EXCLUSIVE and validates in the background.
--   * Each block first checks `pg_constraint` for ANY existing FK on that
--     column (covers both our names and the system-generated names from 06),
--     and `information_schema` that the column type is `uuid`; otherwise it
--     skips. Re-runs are idempotent.
--   * ON DELETE mirrors the Phase 2/3 precedent: SET NULL for nullable scope
--     links (campus/year/term/batch/room/vault), RESTRICT where the child
--     requires the parent (timetable batch), CASCADE for operational rows tied
--     to a profile (marks/cards/loans/assignments/allocations/bookings).
--
-- Ordering: must run AFTER 01-06 (references campuses/batches/academic_years/
-- terms from 01, student_profiles from 02, rooms/staff_profiles from 04).
-- GRANTs unchanged (FKs need no new privileges; RLS policies untouched).
-- Forward-only: no DOWNGRADE path.

-- ---------------------------------------------------------------------------
-- staff_profiles.campus_id -> campuses(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'staff_profiles' AND a.attname = 'campus_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'staff_profiles' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE staff_profiles
      ADD CONSTRAINT fk_staff_profiles_campus
      FOREIGN KEY (campus_id) REFERENCES campuses(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_staff_profiles_campus' AND NOT convalidated) THEN
    ALTER TABLE staff_profiles VALIDATE CONSTRAINT fk_staff_profiles_campus;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- rooms.campus_id -> campuses(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'rooms' AND a.attname = 'campus_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'rooms' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE rooms
      ADD CONSTRAINT fk_rooms_campus
      FOREIGN KEY (campus_id) REFERENCES campuses(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_rooms_campus' AND NOT convalidated) THEN
    ALTER TABLE rooms VALIDATE CONSTRAINT fk_rooms_campus;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- timetable_slots.batch_id -> batches(id) (NOT NULL => RESTRICT)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'timetable_slots' AND a.attname = 'batch_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'timetable_slots' AND column_name = 'batch_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE timetable_slots
      ADD CONSTRAINT fk_timetable_slots_batch
      FOREIGN KEY (batch_id) REFERENCES batches(id) ON DELETE RESTRICT
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_timetable_slots_batch' AND NOT convalidated) THEN
    ALTER TABLE timetable_slots VALIDATE CONSTRAINT fk_timetable_slots_batch;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- timetable_slots.academic_year_id -> academic_years(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'timetable_slots' AND a.attname = 'academic_year_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'timetable_slots' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE timetable_slots
      ADD CONSTRAINT fk_timetable_slots_year
      FOREIGN KEY (academic_year_id) REFERENCES academic_years(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_timetable_slots_year' AND NOT convalidated) THEN
    ALTER TABLE timetable_slots VALIDATE CONSTRAINT fk_timetable_slots_year;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- timetable_slots.term_id -> terms(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'timetable_slots' AND a.attname = 'term_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'timetable_slots' AND column_name = 'term_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE timetable_slots
      ADD CONSTRAINT fk_timetable_slots_term
      FOREIGN KEY (term_id) REFERENCES terms(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_timetable_slots_term' AND NOT convalidated) THEN
    ALTER TABLE timetable_slots VALIDATE CONSTRAINT fk_timetable_slots_term;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- exams.academic_year_id -> academic_years(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'exams' AND a.attname = 'academic_year_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exams' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE exams
      ADD CONSTRAINT fk_exams_year
      FOREIGN KEY (academic_year_id) REFERENCES academic_years(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_exams_year' AND NOT convalidated) THEN
    ALTER TABLE exams VALIDATE CONSTRAINT fk_exams_year;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- exams.term_id -> terms(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'exams' AND a.attname = 'term_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exams' AND column_name = 'term_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE exams
      ADD CONSTRAINT fk_exams_term
      FOREIGN KEY (term_id) REFERENCES terms(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_exams_term' AND NOT convalidated) THEN
    ALTER TABLE exams VALIDATE CONSTRAINT fk_exams_term;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- exam_papers.batch_id -> batches(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'exam_papers' AND a.attname = 'batch_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exam_papers' AND column_name = 'batch_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE exam_papers
      ADD CONSTRAINT fk_exam_papers_batch
      FOREIGN KEY (batch_id) REFERENCES batches(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_exam_papers_batch' AND NOT convalidated) THEN
    ALTER TABLE exam_papers VALIDATE CONSTRAINT fk_exam_papers_batch;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- exam_papers.room_id -> rooms(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'exam_papers' AND a.attname = 'room_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exam_papers' AND column_name = 'room_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE exam_papers
      ADD CONSTRAINT fk_exam_papers_room
      FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_exam_papers_room' AND NOT convalidated) THEN
    ALTER TABLE exam_papers VALIDATE CONSTRAINT fk_exam_papers_room;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- exam_marks.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'exam_marks' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'exam_marks' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE exam_marks
      ADD CONSTRAINT fk_exam_marks_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_exam_marks_student' AND NOT convalidated) THEN
    ALTER TABLE exam_marks VALIDATE CONSTRAINT fk_exam_marks_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- report_cards.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'report_cards' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'report_cards' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE report_cards
      ADD CONSTRAINT fk_report_cards_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_report_cards_student' AND NOT convalidated) THEN
    ALTER TABLE report_cards VALIDATE CONSTRAINT fk_report_cards_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- library_loans.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'library_loans' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'library_loans' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE library_loans
      ADD CONSTRAINT fk_library_loans_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_library_loans_student' AND NOT convalidated) THEN
    ALTER TABLE library_loans VALIDATE CONSTRAINT fk_library_loans_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- library_loans.staff_profile_id -> staff_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'library_loans' AND a.attname = 'staff_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'library_loans' AND column_name = 'staff_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE library_loans
      ADD CONSTRAINT fk_library_loans_staff
      FOREIGN KEY (staff_profile_id) REFERENCES staff_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_library_loans_staff' AND NOT convalidated) THEN
    ALTER TABLE library_loans VALIDATE CONSTRAINT fk_library_loans_staff;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- transport_assignments.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'transport_assignments' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'transport_assignments' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE transport_assignments
      ADD CONSTRAINT fk_transport_assignments_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_transport_assignments_student' AND NOT convalidated) THEN
    ALTER TABLE transport_assignments VALIDATE CONSTRAINT fk_transport_assignments_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- hostel_blocks.campus_id -> campuses(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'hostel_blocks' AND a.attname = 'campus_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'hostel_blocks' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE hostel_blocks
      ADD CONSTRAINT fk_hostel_blocks_campus
      FOREIGN KEY (campus_id) REFERENCES campuses(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_hostel_blocks_campus' AND NOT convalidated) THEN
    ALTER TABLE hostel_blocks VALIDATE CONSTRAINT fk_hostel_blocks_campus;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- hostel_allocations.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'hostel_allocations' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'hostel_allocations' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE hostel_allocations
      ADD CONSTRAINT fk_hostel_allocations_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_hostel_allocations_student' AND NOT convalidated) THEN
    ALTER TABLE hostel_allocations VALIDATE CONSTRAINT fk_hostel_allocations_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- inventory_items.campus_id -> campuses(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'inventory_items' AND a.attname = 'campus_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'inventory_items' AND column_name = 'campus_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE inventory_items
      ADD CONSTRAINT fk_inventory_items_campus
      FOREIGN KEY (campus_id) REFERENCES campuses(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_inventory_items_campus' AND NOT convalidated) THEN
    ALTER TABLE inventory_items VALIDATE CONSTRAINT fk_inventory_items_campus;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- ptm_bookings.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'ptm_bookings' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'ptm_bookings' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE ptm_bookings
      ADD CONSTRAINT fk_ptm_bookings_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE CASCADE
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_ptm_bookings_student' AND NOT convalidated) THEN
    ALTER TABLE ptm_bookings VALIDATE CONSTRAINT fk_ptm_bookings_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- document_vault.student_profile_id -> student_profiles(id)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'document_vault' AND a.attname = 'student_profile_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'document_vault' AND column_name = 'student_profile_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE document_vault
      ADD CONSTRAINT fk_document_vault_student
      FOREIGN KEY (student_profile_id) REFERENCES student_profiles(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_document_vault_student' AND NOT convalidated) THEN
    ALTER TABLE document_vault VALIDATE CONSTRAINT fk_document_vault_student;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- ptm_slots.batch_id -> batches(id): already a real FK in 06; no-op guard so
-- the hardening pass is idempotent even when re-run after 06.
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'ptm_slots' AND a.attname = 'batch_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'ptm_slots' AND column_name = 'batch_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE ptm_slots
      ADD CONSTRAINT fk_ptm_slots_batch
      FOREIGN KEY (batch_id) REFERENCES batches(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_ptm_slots_batch' AND NOT convalidated) THEN
    ALTER TABLE ptm_slots VALIDATE CONSTRAINT fk_ptm_slots_batch;
  END IF;
END $$;

-- ---------------------------------------------------------------------------
-- compliance_reports.academic_year_id -> academic_years(id): already a real FK
-- in 06; no-op guard for idempotency.
-- ---------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint c
    JOIN pg_class t ON t.oid = c.conrelid
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY (c.conkey)
    WHERE t.relname = 'compliance_reports' AND a.attname = 'academic_year_id' AND c.contype = 'f'
  ) AND EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_name = 'compliance_reports' AND column_name = 'academic_year_id' AND data_type = 'uuid'
  ) THEN
    ALTER TABLE compliance_reports
      ADD CONSTRAINT fk_compliance_reports_year
      FOREIGN KEY (academic_year_id) REFERENCES academic_years(id) ON DELETE SET NULL
      NOT VALID;
  END IF;
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_compliance_reports_year' AND NOT convalidated) THEN
    ALTER TABLE compliance_reports VALIDATE CONSTRAINT fk_compliance_reports_year;
  END IF;
END $$;
