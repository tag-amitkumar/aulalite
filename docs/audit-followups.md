# Production audit — deferred follow-ups

Context: a full-codebase audit (2026-09-12) produced 234 independently verified
findings. 198 were fixed on `audit/production-hardening`. This file records
what was deliberately **not** fixed, and why, so none of it is lost.

Everything below was confirmed by reading the code — these are real, not
speculative. They were deferred because the fix needed a design decision, a
schema change with a data migration, an asset nobody could author, or work
spanning more files than one change should touch.

Ordered roughly by severity.

---

## Security

### LTI: duplicate-issuer registrations
**Fixed defensively**, but the real fix is still open. `db::lti::find_by_issuer`
now refuses to guess when two tenants registered the same issuer and the request
carries no `client_id` (it used to silently pick the newest, letting co-tenants
on one LMS hijack each other's launches). Failing closed means those tenants
cannot launch at all until an operator removes the duplicate registration or the
platform starts sending `client_id`. A proper fix surfaces the conflict at
registration time and gives admins a way to resolve it.

### SSO `email_verified`
The SSO path requires an `email_verified` claim that several IdPs never send, so
those IdPs cannot be used at all. Needs a per-connection "trust asserted email"
setting rather than a blanket requirement — a deliberate security trade-off that
should be an explicit, audited per-tenant choice.

### Stripe subscription events are not checked against the tenant's subscription
`db::billing::apply_stripe_subscription_event` upserts on any
`customer.subscription.*` event without confirming it belongs to the tenant's
current `stripe_subscription_id`. Fix: locked read first (mirroring
`apply_stripe_status_event` directly below it), then apply only when no row
exists, the stored id is empty, or it matches. A mismatch should log and return
200 — never a retryable error, or Stripe will redeliver forever.

---

## Correctness

### Progress totals disagree between teacher and student views
The student's own course progress counts lessons **and** module quizzes; the
teacher's roster rollup counts lessons only, so the same student shows two
different percentages. Fix needs `db::progress::course_student_progress` to
return a per-student module-quiz completion count.

### `/v1/me/progress` is N+1
Three extra queries per enrolled course. Fix: fold into
`db::progress::my_course_progress` with `LEFT JOIN LATERAL`, or batch with
`= ANY($1)`.

### Audit-log pagination can skip whole events
The keyset pages on `created_at` with no `id` tiebreaker, so events sharing a
timestamp are silently dropped from the page boundary. Fix: page on
`(created_at, id)` and index to match.

### Quiz best-score is computed as two independent maxima
`handlers/quizzes.rs` takes `max(score_points)` and `max(max_points)` separately
over a student's attempts, so a best percentage can be assembled from two
different attempts. The `db/quizzes.rs` list and rollup paths were fixed to use
`DISTINCT ON`; the quiz-detail path still has the bug, so the detail page and the
list page can disagree.

### Flashcard intervals
`MAX_INTERVAL_DAYS` now clamps new writes, but rows already persisted with an
oversized `interval_days` keep it (the write-site clamp keeps `due_date` valid).
Needs a one-off backfill. Separately, the frontend SM-2 preview (kinetics
`ui-learn`) is not clamped, so past ~586 days the previewed next-due date
disagrees with the stored one.

---

## Unbounded queries (work now, degrade with scale)

- Discussion thread and post listings: no `LIMIT`, no pagination.
- `GET /v1/platform/tenants`: lists every tenant on the platform, unbounded, and
  aggregates member counts across all of them.
- Plagiarism: fetches all fingerprints and compares them O(n²) in process.
- Announcements and notes list endpoints: same unbounded pattern.

## Architecture

### One Redis connection + one spawned task per live-room WebSocket
Each connected participant holds a dedicated Redis subscriber connection. This
will hit connection limits well before the user count justifies it. The fix is a
single long-lived `SubscriberClient` on the broker with a `psubscribe` to
`aulalite:room:*:events` and in-process fan-out — a real rewrite of the hot path,
not a patch.

---

## Built but unreachable

These are complete, compiled, tested modules that no route mounts. Either wire
them up or delete them; leaving them is the worst of both.

- **Three ERP "smart" panels (~6,000 lines)** — need mounting in
  `crates/shell-web/src/routes/erp_smart.rs` (plus its `smart_hub_links_every_surface`
  SSR test).
- **`CourseCoverEditor`** — complete and correct; mount in `CourseEditTab` in
  `crates/shell-web/src/routes/course_detail.rs` and wire `on_changed` to `patch_course`.
- **`use_focus_trap` / `FocusTrap`** — exported and documented as the dialog
  Tab-containment layer, used by nothing. The three existing traps work, so this
  is unused-public-API hygiene, not an accessibility regression.

## Missing backend endpoints (frontend is blocked on these)

- **Peer-review config** is PUT-only with no GET, so the config form cannot
  hydrate and silently resets stored values on every save. Needs a GET.
- **Peer-review submission read**: the reviewer queue links to `/submissions/{id}`,
  a route that does not exist. Needs
  `GET /v1/peer-review/allocations/{id}/submission`.
- **Calendar `.ics` feed** is advertised as "subscribable" but requires a session
  bearer, so no calendar client can reach it. Needs a feed-token table and a
  token-authenticated route — or remove the Subscribe affordance.

## Other

- **SCORM** launch now returns a clean `scorm_package_not_extracted` 400 instead
  of a presigned URL that 404s inside the iframe. Extraction is genuinely
  unimplemented; it needs an unzip worker and same-origin asset serving. The
  frontend SCORM tab is still visible, so the user-visible change is from a
  broken player to an error toast — hide the tab until extraction ships.
- **Public marketing page loads 12 images from `picsum.photos`.** A third-party
  host serving random images on the product's own landing page. Needs real
  self-hosted assets under `crates/shell-web/public/assets/marketing/` plus an
  update to `service-worker.js` `PRECACHE_URLS`. All 12 are `alt=""` decorative.
- **Native live-room viewers drop backend-issued TURN servers.** `ice_servers` is
  never deserialized in `shell-web`'s `JoinResp` and never threaded into
  `live_room_whep::view`. Currently harmless — `services::ice` only appends TURN
  when `AULALITE_TURN_URL` is set, and both compose files leave it empty — but
  the moment TURN is configured, native viewers behind symmetric NAT will fail.
- **Duplicate verified email across two Firebase UIDs** yields a permanent opaque
  500. Needs a `ProvisionError` variant plus handling in `auth/middleware.rs`.
- **Cross-tenant `grievances.assigned_to`** is not tenant-scoped at the schema
  level (composite FK would fix it).
- **`room_bookings` has no overlap constraint.** Conflict detection is
  handler-side only; concurrent requests can double-book. Wants an `EXCLUDE`
  constraint over `(tenant_id, room_id, tstzrange(starts_at, ends_at))`
  `WHERE status = 'booked'` (requires `btree_gist`).

---

## Testing gaps worth closing

- No test asserts that routes are actually behind `require_auth` / CORS /
  security-header / rate-limit layers — every integration test stubs
  `RequestContext` in, so a route accidentally mounted on the public router
  would not be caught.
- No regression test for lesson `release_at` / `lesson_prerequisites` gating on
  `PUT /v1/courses/{cid}/lessons/{lid}/completion`.
- No regression test for the `(live_session, whiteboard)` upload kind, which was
  500ing until migration `20260912000007`.
- Integration tests for the report-card IDOR and the exam-paper PATCH 500, both
  fixed in this pass.
