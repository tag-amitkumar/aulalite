-- migrations/20261104000094_course_unpublished_status.sql
--
-- A published course can be unpublished (and published again). Unpublishing
-- blocks NEW student enrollments only; students already enrolled keep access,
-- and live classes in the course are unaffected. Allowed transitions live in
-- `db::courses::is_valid_status_transition`.

ALTER TABLE courses DROP CONSTRAINT courses_status_check;
ALTER TABLE courses
    ADD CONSTRAINT courses_status_check
    CHECK (status IN ('draft', 'published', 'unpublished', 'archived'));
