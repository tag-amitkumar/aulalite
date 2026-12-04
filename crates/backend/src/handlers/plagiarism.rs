// crates/backend/src/handlers/plagiarism.rs
//! Plagiarism similarity report for an assignment's submissions.
//!
//! Compares every submission's text answer against the OTHER submissions of the
//! SAME assignment using the pure shingle-fingerprint similarity in
//! `services::plagiarism`. Staff-gated end to end.
//!
//! Routes (all under the authed router):
//!   * GET  /v1/assignments/{id}/plagiarism            — pairs with similarity
//!         >= `min_score` (default 0.3), each with the two student ids + score,
//!         sorted by score descending. Staff-only. Bounded: an assignment with
//!         more than `MAX_REPORT_SUBMISSIONS` fingerprinted submissions is
//!         refused with `too_many_submissions_for_report` rather than compared.
//!   * POST /v1/assignments/{id}/plagiarism/recompute   — (re)build fingerprints
//!         for every submission of the assignment from its current text answer.
//!         Staff-only. Returns how many fingerprints were written.
//!
//! Fingerprints are normally kept fresh by a best-effort hook in the submission
//! handler (see `db::plagiarism::upsert_fingerprint`); recompute is the
//! authoritative rebuild for backfills or after bulk edits.
use axum::extract::{Extension, Path, Query, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::services::plagiarism;
use crate::AppState;

/// Default similarity threshold for a pair to appear in the report.
const DEFAULT_MIN_SCORE: f64 = 0.3;

/// Ceiling on the number of fingerprinted submissions a single report will
/// compare. The comparison is O(n^2) over student-controlled text, so an
/// unbounded assignment is a CPU amplifier; above this the caller must narrow
/// the scope rather than have one request burn a core.
///
/// This is enforced at the FETCH too: we ask the database for
/// `MAX_REPORT_SUBMISSIONS + 1` rows, so an assignment with 50k submissions
/// costs one bounded query and a 422 rather than tens of megabytes of
/// `BIGINT[]` pulled into memory only to be thrown away.
const MAX_REPORT_SUBMISSIONS: usize = 1_000;

#[derive(Deserialize)]
pub struct ReportQuery {
    /// Minimum similarity (0.0..=1.0) for a pair to be reported. Clamped to the
    /// valid range; defaults to `DEFAULT_MIN_SCORE`.
    pub min_score: Option<f64>,
}

#[derive(Serialize)]
pub struct PairDto {
    pub submission_a_id: Uuid,
    pub student_a_id: Uuid,
    pub submission_b_id: Uuid,
    pub student_b_id: Uuid,
    /// Similarity in `0.0..=1.0` (max of Jaccard / containment).
    pub score: f64,
}

#[derive(Serialize)]
pub struct ReportDto {
    pub assignment_id: Uuid,
    pub min_score: f64,
    /// Number of submissions that had a stored fingerprint and were compared.
    pub compared: usize,
    pub pairs: Vec<PairDto>,
}

#[derive(Serialize)]
pub struct RecomputeDto {
    pub assignment_id: Uuid,
    /// How many submissions had a non-empty text answer and were fingerprinted.
    pub fingerprinted: usize,
    /// How many submissions were skipped (no/empty text answer).
    pub skipped: usize,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/assignments/{id}/plagiarism", routing::get(report))
        .route(
            "/v1/assignments/{id}/plagiarism/recompute",
            routing::post(recompute),
        )
}

fn is_org_admin(ctx: &RequestContext) -> bool {
    ctx.can_manage_organization()
}

/// Course-scoped staff gate (course owner / active teacher-ta member / org_admin
/// / platform_admin). `platform_admin` always passes.
async fn require_course_staff(
    state: &AppState,
    ctx: &RequestContext,
    course_id: Uuid,
) -> Result<(), ApiError> {
    if ctx.can_manage_organization() {
        return Ok(());
    }
    if !db::courses::caller_can_staff_course(
        &state.pool,
        course_id,
        ctx.user_id,
        ctx.tenant_id,
        is_org_admin(ctx),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// Resolve the assignment's course (under RLS) so we can staff-gate, returning
/// the course id. 404 if the assignment doesn't exist in this tenant.
async fn assignment_course(
    state: &AppState,
    ctx: &RequestContext,
    tenant: Uuid,
    assignment_id: Uuid,
) -> Result<Uuid, ApiError> {
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let assn = db::assignments::fetch_by_id(&mut tx, assignment_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(assn.course_id)
}

/// Every `(i, j)` with `i < j` — the dense walk, kept for the `min_score == 0`
/// case where a zero-similarity pair is still a reportable pair.
fn all_pairs(n: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            out.push((i, j));
        }
    }
    out
}

/// The `(i, j)` pairs (`i < j`) of documents that share at least one shingle,
/// found through an inverted shingle index rather than by comparing everything
/// with everything.
///
/// Each pair appears exactly once no matter how many shingles it shares: the
/// `stamp` array records the `i` a document was last collected for, which is a
/// clear-free way to dedupe within one row of the walk.
///
/// The index is ONE sorted `(shingle, document)` array, not a map of per-shingle
/// posting vectors. The corpus this runs on is up to `MAX_REPORT_SUBMISSIONS`
/// fingerprints whose combined length is driven by student text, so the index
/// has as many entries as the fingerprints have shingles — and a hash entry plus
/// its own heap-allocated posting list costs several times the 8 bytes of the
/// shingle it indexes. A flat array is one allocation of 16 bytes per entry and
/// keeps the peak memory of the report in the same order as the fingerprints
/// themselves rather than a multiple of them.
///
/// Pure so it is unit-testable; it decides only WHICH pairs are scored, never
/// what they score.
fn overlapping_pairs(docs: &[&[u64]]) -> Vec<(usize, usize)> {
    let total: usize = docs.iter().map(|doc| doc.len()).sum();
    let mut postings: Vec<(u64, u32)> = Vec::with_capacity(total);
    for (idx, doc) in docs.iter().enumerate() {
        for &shingle in doc.iter() {
            postings.push((shingle, idx as u32));
        }
    }
    // Sorting by the tuple groups each shingle's documents into a contiguous
    // run, ascending by document index within the run.
    postings.sort_unstable();

    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut stamp: Vec<usize> = vec![usize::MAX; docs.len()];
    for (i, doc) in docs.iter().enumerate() {
        for &shingle in doc.iter() {
            let start = postings.partition_point(|&(s, _)| s < shingle);
            for &(s, other) in &postings[start..] {
                if s != shingle {
                    break;
                }
                let j = other as usize;
                if j > i && stamp[j] != i {
                    stamp[j] = i;
                    out.push((i, j));
                }
            }
        }
    }
    out
}

async fn report(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(assignment_id): Path<Uuid>,
    Query(q): Query<ReportQuery>,
) -> Result<Json<ReportDto>, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let course_id = assignment_course(&s, &ctx, tenant, assignment_id).await?;
    require_course_staff(&s, &ctx, course_id).await?;

    let min_score = q.min_score.unwrap_or(DEFAULT_MIN_SCORE).clamp(0.0, 1.0);

    // One more than we are willing to compare: if the extra row comes back the
    // corpus is over the ceiling, and we refuse without having loaded it all.
    let fetch_limit = MAX_REPORT_SUBMISSIONS as i64 + 1;
    let fps = db::plagiarism::list_fingerprints_for_assignment(
        &s.pool,
        tenant,
        assignment_id,
        fetch_limit,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if fps.len() > MAX_REPORT_SUBMISSIONS {
        return Err(ApiError::Validation(
            "too_many_submissions_for_report".into(),
        ));
    }
    let compared = fps.len();

    // The pairwise walk is synchronous CPU over fingerprints whose size is
    // driven by student-submitted text, so it does not belong on an async
    // worker thread. `fps` is owned, so it moves in cleanly.
    let pairs = tokio::task::spawn_blocking(move || {
        let docs: Vec<&[u64]> = fps.iter().map(|f| f.shingles.as_slice()).collect();
        // A pair with no shingle in common has an intersection of 0, so both
        // Jaccard and containment are exactly 0 and it can never clear a
        // POSITIVE threshold. Visiting only the pairs that share a shingle
        // therefore reports exactly the same pairs with exactly the same
        // scores, while skipping the bulk of the dense n^2 walk on a corpus of
        // unrelated submissions. At `min_score == 0.0` every pair qualifies,
        // zero-similarity ones included, so that case keeps the dense walk.
        let candidates = if min_score > 0.0 {
            overlapping_pairs(&docs)
        } else {
            all_pairs(docs.len())
        };

        let mut pairs: Vec<PairDto> = Vec::new();
        for (i, j) in candidates {
            let a = &fps[i];
            let b = &fps[j];
            // Two submissions from the same student would only happen if data
            // drifted; skip self-pairs defensively.
            if a.student_user_id == b.student_user_id {
                continue;
            }
            let score = plagiarism::similarity(&a.shingles, &b.shingles);
            if score >= min_score {
                pairs.push(PairDto {
                    submission_a_id: a.submission_id,
                    student_a_id: a.student_user_id,
                    submission_b_id: b.submission_id,
                    student_b_id: b.student_user_id,
                    score,
                });
            }
        }
        // Highest similarity first; tie-break stably on the submission ids so
        // the ordering is deterministic across calls.
        pairs.sort_by(|x, y| {
            y.score
                .partial_cmp(&x.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| x.submission_a_id.cmp(&y.submission_a_id))
                .then_with(|| x.submission_b_id.cmp(&y.submission_b_id))
        });
        pairs
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(ReportDto {
        assignment_id,
        min_score,
        compared,
        pairs,
    }))
}

async fn recompute(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(assignment_id): Path<Uuid>,
) -> Result<Json<RecomputeDto>, ApiError> {
    let tenant = ctx.tenant_id.ok_or(ApiError::Forbidden)?;
    let course_id = assignment_course(&s, &ctx, tenant, assignment_id).await?;
    require_course_staff(&s, &ctx, course_id).await?;

    // One tx for the whole rebuild: read every submission, fingerprint the ones
    // with text, and upsert. All under the tenant GUC for RLS.
    let mut tx = db::begin_with_context(&s.pool, ctx.user_id, Some(tenant))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let submissions = db::submissions::list_for_assignment(&mut tx, assignment_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut fingerprinted = 0usize;
    let mut skipped = 0usize;
    for sub in &submissions {
        let text = sub.text_answer.as_deref().unwrap_or("");
        let fp = plagiarism::fingerprint(text);
        if fp.is_empty() {
            skipped += 1;
            continue;
        }
        db::plagiarism::upsert_fingerprint_tx(
            &mut tx,
            tenant,
            sub.id,
            assignment_id,
            sub.student_user_id,
            &fp,
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        fingerprinted += 1;
    }

    db::audit::emit_audit_event(
        &mut tx,
        tenant,
        ctx.user_id,
        "plagiarism.recompute",
        "assignment",
        assignment_id,
        Some(serde_json::json!({
            "fingerprinted": fingerprinted,
            "skipped": skipped,
        })),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(RecomputeDto {
        assignment_id,
        fingerprinted,
        skipped,
    }))
}

#[cfg(test)]
mod tests {
    use super::{all_pairs, overlapping_pairs};

    fn sorted(mut pairs: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        pairs.sort_unstable();
        pairs
    }

    #[test]
    fn all_pairs_is_the_dense_upper_triangle() {
        assert!(all_pairs(0).is_empty());
        assert!(all_pairs(1).is_empty());
        assert_eq!(all_pairs(3), vec![(0, 1), (0, 2), (1, 2)]);
    }

    #[test]
    fn overlapping_pairs_skips_documents_with_nothing_in_common() {
        let a: &[u64] = &[1, 2, 3];
        let b: &[u64] = &[3, 4];
        let c: &[u64] = &[5, 6];
        assert_eq!(sorted(overlapping_pairs(&[a, b, c])), vec![(0, 1)]);
    }

    #[test]
    fn overlapping_pairs_emits_each_pair_once() {
        // Sharing many shingles must not emit the pair many times.
        let a: &[u64] = &[1, 2, 3, 4];
        let b: &[u64] = &[1, 2, 3, 4];
        assert_eq!(overlapping_pairs(&[a, b]), vec![(0, 1)]);
    }

    #[test]
    fn overlapping_pairs_handles_empty_and_single_documents() {
        let empty: &[u64] = &[];
        let one: &[u64] = &[7];
        assert!(overlapping_pairs(&[]).is_empty());
        assert!(overlapping_pairs(&[one]).is_empty());
        assert!(overlapping_pairs(&[empty, one]).is_empty());
        assert!(overlapping_pairs(&[empty, empty]).is_empty());
    }

    #[test]
    fn overlapping_pairs_is_a_subset_of_the_dense_walk() {
        // Whatever the filter returns must be a sub-multiset of the dense walk,
        // so enabling it can never invent a pair the old code would not score.
        let a: &[u64] = &[1, 2];
        let b: &[u64] = &[2, 3];
        let c: &[u64] = &[3, 4];
        let d: &[u64] = &[9];
        let docs = [a, b, c, d];
        let filtered = sorted(overlapping_pairs(&docs));
        let dense = all_pairs(docs.len());
        assert!(filtered.iter().all(|p| dense.contains(p)));
        assert_eq!(filtered, vec![(0, 1), (1, 2)]);
    }
}
