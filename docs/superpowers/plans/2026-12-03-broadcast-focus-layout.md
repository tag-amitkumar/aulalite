# Broadcast compact top + full-screen mode Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give the teacher's whiteboard most of the screen while live, and add a Full screen class mode.

**Architecture:** Markup changes in the Dioxus broadcast component (root classes, a stage top bar, a focus signal with browser-fullscreen JS) plus one CSS block appended to both identical `components.css` copies. No media/socket/whiteboard logic changes.

**Tech Stack:** Rust + Dioxus 0.6 (web/wasm), `document::eval`, plain CSS.

**Spec:** `docs/superpowers/specs/2026-12-03-broadcast-focus-layout-design.md`

## Global Constraints
- Board keeps `aspect-ratio: 5 / 3`; never stretch it.
- `broadcast-self-video` stays one DOM node in every mode (CSS-only repositioning).
- `crates/design-system/assets/components.css` and `crates/shell-web/public/assets/components.css` stay byte-identical, CRLF line endings.
- Student view (`.live-room-view`) unchanged; every new rule is scoped under `.live-room-broadcast`.
- Never run rustfmt on a crate root; format only touched files.

## Review Focus
- Esc pressed in full screen → focus mode ends too (no half state with the shell hidden).
- Browser refuses full screen (iOS Safari, iframe) → focus mode still hides the menu/top bar and the button exits it.
- Class ended while in full screen → page leaves full screen.
- Window narrower than 720px → stacked layout still usable; focus mode does not hide controls.
- Dock collapsed in focus mode → board widens and re-measures (board key includes focus).

---

### Task 1: Root classes + focus state + stage top bar

**Files:**
- Modify: `crates/features-courses/src/live_room_broadcast.rs` (root div ~1151, PageHeader 1152, health section 1159-1193, Live branch 1212-1278, board key 1377)

**Interfaces:**
- Produces: `fn broadcast_root_class(dock_collapsed: bool, live: bool, focus: bool) -> String` → `"live-room-broadcast"` plus `live-room-broadcast--dock-collapsed`, `live-room-broadcast--live`, `live-room-broadcast--focus` as flags apply. CSS classes `broadcast-topbar`, `broadcast-fullscreen-toggle`.

- [ ] Step 1: unit test `broadcast_root_class_flags` asserting `(false,false,false)` → `"live-room-broadcast"`, `(true,true,true)` contains all three modifiers, `(false,false,true)` has no `--focus` (focus only while live).
- [ ] Step 2: run `cargo test -p features-courses broadcast_root_class` → fails (not defined).
- [ ] Step 3: implement helper; add `focus: Signal<bool>`; on wasm a `use_future` eval listening to `fullscreenchange` sends `false` when `document.fullscreenElement` is null → `focus.set(false)`. Toggle button: entering sets focus true and evals `document.documentElement.requestFullscreen?.().catch(()=>{})`; leaving sets false and evals `document.fullscreenElement && document.exitFullscreen()`. `use_drop` exits full screen. PageHeader rendered only when not live. Health section rendered at top only when not `PublishState::Live`; when live, `LiveRoomHealthStrip` + diagnostics toggle render inside a new `div.broadcast-topbar` together with the tabs, `broadcast-status` badges and the Full screen button (label "Full screen" / "Exit full screen"); diagnostics sheet/notice render under the top bar. Board `key` adds `{focus}`.
- [ ] Step 4: `cargo test -p features-courses broadcast_root_class` passes; `cargo check -p features-courses --target wasm32-unknown-unknown` clean.
- [ ] Step 5: commit.

### Task 2: CSS block

**Files:**
- Modify (append, identical): both `components.css` copies.

- [ ] Step 1: append block: `--live` hides nothing extra but tightens stage padding/gaps; `.broadcast-topbar` one flex row (wrap allowed) with tabs, badges, compact health strip, buttons; teacher board hides `.live-panel-title` and keeps tools on one row (smaller gaps, nowrap where it fits); board width `min(100%, calc((100dvh - var(--bc-board-offset)) * 5 / 3))` with offset tuned in preview. Focus: `body:has(.live-room-broadcast--focus)` hides `.app-side`, `.app-topbar`, removes `.app-content` padding; room height `100dvh`; `.broadcast-controls` `order` before the stage body as a compact row; self-view `position:absolute` top-right tile of the stage; `.live-stage-body--board` single column; dock full height with internal scroll.
- [ ] Step 2: `cmp` the two copies; `tr -cd '\r' | wc -c` equals line count.
- [ ] Step 3: commit.

### Task 3: Build + isolated preview

- [ ] Step 1: build the web root like `D:\resonance-work\release11\build-r11.sh` into `D:\resonance-work\release12` (aborts if a class is live), image = running frontend image with new web root (`resonance-r12-frontend:final`).
- [ ] Step 2: run it on the isolated e2e stack (not live); screenshot teacher broadcast on the Whiteboard tab at 1366×768 and 1920×1080, normal and full screen; check board is 5:3, nothing below the board in focus mode, Esc exits.
- [ ] Step 3: report to owner; deploy only on their go-ahead.
