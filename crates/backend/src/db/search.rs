// crates/backend/src/db/search.rs
//! Structured search (Postgres pg_trgm) backing the `/v1/search` endpoint.
//!
//! Visibility is the load-bearing concern here: search MUST NOT leak content
//! the caller cannot already see via the existing list endpoints. We reuse the
//! exact scoping semantics defined elsewhere in the codebase:
//!
//!  * Course visibility mirrors `db::courses::list_for_caller`:
//!    an org_admin sees every course in the active tenant; everyone else sees
//!    only courses they own OR have an ACTIVE row in `course_memberships` for.
//!  * Assignment draft/published gating mirrors the assignments list handler
//!    (`handlers::assignments::list_course_inner` / `db::assignments::list_by_course`):
//!    course staff (org_admin, owner, or active teacher/ta member) may see
//!    drafts; everyone else sees only `published` assignments. Assignments are
//!    further constrained to the set of courses the caller can read.
//!
//! All queries run inside a single transaction with the RLS GUCs
//! (`app.user_id`, `app.tenant_id`) set, so tenant isolation is enforced both
//! by the explicit `tenant_id = $` predicate and by the RLS policies on
//! `courses` / `assignments`.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CourseHitRow {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub status: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AssignmentHitRow {
    pub id: Uuid,
    pub course_id: Uuid,
    pub course_slug: String,
    pub title: String,
    pub status: String,
}

/// Search courses the caller may read, ranked by trigram similarity on the
/// title. Matches on title OR description (ILIKE substring OR `% q` trigram).
///
/// Visibility reuses `db::courses::list_for_caller`: org_admin → all courses in
/// tenant; otherwise owner OR active course membership.
pub async fn search_courses(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    is_org_admin: bool,
    q: &str,
    limit: i64,
) -> sqlx::Result<Vec<CourseHitRow>> {
    let mut tx = pool.begin().await?;
    super::set_request_guc(&mut tx, user_id, Some(tenant_id)).await?;

    // `$3` is the raw query string; we build the ILIKE pattern in SQL so the
    // literal `%`/`_` in the user's input are treated as data (escaped) rather
    // than wildcards — '%' || $3 || '%' concatenates around the verbatim term.
    let visibility = if is_org_admin {
        // org_admin: every course in the active tenant.
        "TRUE"
    } else {
        // owner OR active course membership.
        "(c.owner_user_id = $2 OR EXISTS (
             SELECT 1 FROM course_memberships cm
              WHERE cm.course_id = c.id
                AND cm.user_id = $2
                AND cm.tenant_id = $1
                AND cm.status = 'active'))"
    };

    let sql = format!(
        "SELECT c.id, c.slug, c.title, c.status
           FROM courses c
          WHERE c.tenant_id = $1
            AND {visibility}
            AND (
                  c.title ILIKE '%' || $3 || '%'
               OR c.description ILIKE '%' || $3 || '%'
               OR c.title % $3
               OR c.description % $3
            )
          ORDER BY similarity(c.title, $3) DESC, c.title ASC
          LIMIT $4"
    );

    let rows = sqlx::query_as::<_, CourseHitRow>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .bind(q)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Search assignments within courses the caller may read, ranked by trigram
/// similarity on the title. Draft/published gating mirrors the assignments
/// list: course staff (org_admin / owner / active teacher|ta) may see drafts;
/// everyone else only sees `published` assignments. Joins `courses` to expose
/// `course_slug` and to apply the same course visibility as `search_courses`.
pub async fn search_assignments(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    is_org_admin: bool,
    q: &str,
    limit: i64,
) -> sqlx::Result<Vec<AssignmentHitRow>> {
    let mut tx = pool.begin().await?;
    super::set_request_guc(&mut tx, user_id, Some(tenant_id)).await?;

    // Course-read visibility (same expression as search_courses).
    let course_visible = if is_org_admin {
        "TRUE"
    } else {
        "(c.owner_user_id = $2 OR EXISTS (
             SELECT 1 FROM course_memberships cm
              WHERE cm.course_id = c.id
                AND cm.user_id = $2
                AND cm.tenant_id = $1
                AND cm.status = 'active'))"
    };

    // Draft gating: org_admin sees drafts everywhere; otherwise the caller must
    // be course staff (owner OR active teacher/ta member) for THAT course to see
    // its drafts. Published assignments are visible to any reader.
    let draft_ok = if is_org_admin {
        "TRUE"
    } else {
        "(c.owner_user_id = $2 OR EXISTS (
             SELECT 1 FROM course_memberships sm
              WHERE sm.course_id = c.id
                AND sm.user_id = $2
                AND sm.tenant_id = $1
                AND sm.status = 'active'
                AND sm.role IN ('teacher','ta')))"
    };

    let sql = format!(
        "SELECT a.id, a.course_id, c.slug AS course_slug,
                a.title, a.status::text AS status
           FROM assignments a
           JOIN courses c ON c.id = a.course_id
          WHERE a.tenant_id = $1
            AND c.tenant_id = $1
            AND {course_visible}
            AND (a.status = 'published' OR {draft_ok})
            AND (
                  a.title ILIKE '%' || $3 || '%'
               OR a.instructions_md ILIKE '%' || $3 || '%'
               OR a.title % $3
               OR a.instructions_md % $3
            )
          ORDER BY similarity(a.title, $3) DESC, a.title ASC
          LIMIT $4"
    );

    let rows = sqlx::query_as::<_, AssignmentHitRow>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .bind(q)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(rows)
}
