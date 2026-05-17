# UI Polish Initiative — Retrospective

Date: 2026-05-17
Status: Plans A–D shipped; follow-up Plan E recommended.

## Summary

A four-plan polish initiative — Foundation (tokens v2 + fonts), Primitives (13 components), Patterns (7 composites), Surfaces (9 surface families + cleanup) — completed end to end. Roughly **55 commits** on `main` from `abac000` through Plan D Task 10 closeout, plus 4 plan documents and this retro.

The AulaLite design-system crate now carries:
- A token vocabulary (11-step ramps for 4 brand chromatic + 5 semantic + 1 neutral; type / spacing / radius / shadow / motion scales; dark-mode-ready `[data-theme="dark"]` placeholder).
- 13 primitives with full state coverage (default / hover / active / focus / focus-visible / disabled / error).
- 8 composite patterns (Field, Table, CardList, EmptyState, Skeleton, Toast, PageHeader, Loading).
- Self-hosted Source Serif 4 + Inter variable fonts.

The shell-web surfaces (auth, dashboard, course list, course detail, course builder, schedule, assignments, live room, page transitions) all adopt these primitives + patterns. Density-tier discipline (roomy on hero, compact on workhorse) applied per surface.

## Vision spec success criteria

| # | Criterion | Status |
|--|--|--|
| 1 | Visitor describes AulaLite as "polished" / "premium" | Deferred — qualitative |
| 2 | Every primitive has full state coverage | **Met** |
| 3 | Surfaces render without hardcoded hex / rem / px outside variant tables | **Partial** — `.app-side`, `.live-room-*` panes, error/banner backgrounds retain raw hex |
| 4 | `cargo test --workspace` green modulo 2 pre-existing failures | **Met** |
| 5 | Lighthouse a11y + best practices ≥ 90 on dashboard / course-detail / live-room | Deferred — not run |
| 6 | Filling `[data-theme="dark"]` ships dark mode with zero Rust changes | **Not quite** — residual hex in (3) blocks the zero-Rust flip |

Criteria 3 and 6 are coupled; closing the token-audit gap below converts both to Met.

## What's deferred to Plan E (recommended)

1. **Token-only audit on residual surface CSS.** `.app-side` (sidebar bg), `.live-room-video-area` / `.live-room-broadcast-controls` / `.replay-video-pane` (video panes), `.live-room-banner`, `.system-state--error`, and the white-on-dark rgba literals in `.app-side`. Introduce `--color-ink-sidebar`, `--color-ink-stage`, `--color-banner-warm`, `--color-state-error-bg`, `--color-on-ink-{strong,subtle}` and populate the empty `[data-theme="dark"]` block. This closes criteria 3 and 6.
2. **Toast adoption.** Wire `use_toast_sender` into at least 3 production paths (course save, assignment publish, signin error). The primitive ships in Plan C but has no consumer yet.
3. **Lighthouse pass.** Run on dashboard, course-detail, live-room; document scores.
4. **Visual regression baseline.** Capture Playwright screenshots of key surfaces before any further changes.
5. **Font subsetting.** Current self-hosted variable WOFF2s total ~3.7 MB combined. Latin subset would cut ~90% transfer.
6. **`components.css` split.** Currently ~1900 lines; split per primitive when it crosses ~2500 or becomes a merge hotspot.

## Known minor follow-ups

- `--motion-medium` duration changed from 180ms to 200ms during Plan A; no current consumers, harmless.
- 5 `Tab` literals in `course_detail.rs` pass `disabled: false` redundantly (the field has `#[derive(Default)]`). Cosmetic.
- 6 of the OutlineTab rename / add / reorder handlers in `shell-web/src/routes/course_detail.rs` still use `if ...is_ok() { restart() }`. Only the two rename handlers were migrated to `tracing::warn!` per Plan D Task 0e. The other four are pre-existing patterns.
- `--card-list-columns` renamed to `--ds-card-list-columns` (Plan D Task 0d).
- `.course-title-row` / `.course-title-edit` CSS rules deleted (Plan D Task 4) since PageHeader's `actions` slot now owns the admin Edit affordance.

## Mobile and desktop shells

Out of scope per vision spec. The `crates/shell-mobile` and `crates/shell-desktop` crates have not been touched. Once they adopt design-system primitives + tokens, dark mode and density tiers ride along automatically.

## What "done" looks like for the next phase

A small Plan E targeting items 1, 2, 3 of the deferred list above. With that complete:
- Criteria 3, 5, 6 of the vision spec move to Met.
- The Toast primitive has at least one production consumer (regression risk dropped).
- Lighthouse scores are documented.

After Plan E, the UI polish initiative legitimately exits. Item 5 (font subsetting) and 6 (CSS split) are independent performance follow-ups that can run on their own schedule.

## Total impact

- **Commits:** ~55 on `main`.
- **Lines added (net):** ~15,800 (including 4 self-hosted font binaries which dominate the bytes count).
- **Tests added:** ~50 SSR tests across primitives + composites + surfaces.
- **Files touched:** 80+ across `crates/design-system`, `crates/features-courses`, `crates/features-auth`, `crates/shell-web`.
- **Workspace test failures pre/post:** 2 pre-existing failures both before and after (`backend audit_seed`, `features-courses live_room_smoke replay_renders_loading_initially`). No new regressions introduced.
