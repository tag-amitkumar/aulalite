-- migrations/20261105000097_course_class_time.sql
--
-- A course's regular class time (e.g. 09:00-10:00). Wall-clock time in the
-- academy's own timezone, so plain TIME without zone. Both NULL = no class
-- time set; the CHECK keeps the pair consistent and the range forward.

ALTER TABLE courses
    ADD COLUMN IF NOT EXISTS class_start_time TIME,
    ADD COLUMN IF NOT EXISTS class_end_time TIME;

ALTER TABLE courses
    ADD CONSTRAINT courses_class_time_pair_chk CHECK (
        (class_start_time IS NULL AND class_end_time IS NULL)
        OR (class_start_time IS NOT NULL AND class_end_time IS NOT NULL
            AND class_end_time > class_start_time)
    );
