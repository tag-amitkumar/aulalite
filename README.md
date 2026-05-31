<div align="center">

<img src="crates/shell-web/public/assets/brand/aulalite-wordmark.svg" alt="AulaLite — Live Learning Academy" width="360">

### A premium, multi-tenant Learning Management System where **live online classes are the headline feature** — built in Rust, end to end.

[![Rust](https://img.shields.io/badge/Rust-2021-CE412B?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Dioxus](https://img.shields.io/badge/UI-Dioxus%200.7-1A1A2E)](https://dioxuslabs.com/)
[![Axum](https://img.shields.io/badge/API-Axum-2E6E58)](https://github.com/tokio-rs/axum)
[![License](https://img.shields.io/badge/License-Proprietary-8f243d)]()
[![Status](https://img.shields.io/badge/Status-Pre--beta-b08842)]()

</div>

---

## What is AulaLite?

**AulaLite** (operated by **Elementors**, `elementors.guru`) is a lightweight, multi-tenant SaaS LMS for tutoring centres, language schools, coaching institutes, and independent tutors. *Aula* — the lecture hall — is the heart of the product: scheduling, teaching, recording, and reviewing **live online classes**, wrapped in a full LMS surface (courses, lessons, assignments, grading, files, analytics, billing, notifications).

It is **Rust from the browser to the database**: a single [Dioxus](https://dioxuslabs.com/) codebase ships to **web, desktop, and mobile**, backed by an [Axum](https://github.com/tokio-rs/axum) API over PostgreSQL, Redis, RustFS, and [MediaMTX](https://github.com/bluenviron/mediamtx), with Firebase Auth for identity only.

The UI is composed with the in-house [**dioxus-kinetics**](https://github.com/ChiranjibChaudhuri/dioxus-kinetics) component library (glass materials, motion, metric cards, command palette, data tables) layered over a bespoke warm-cream **"Elite Academy"** design system.

---

## Highlights

- 🎥 **Live classroom** — teacher WebRTC publish (WHIP) + student watch (WHEP) via MediaMTX, with real-time chat, hand-raise, presence, kick, and teacher→student stage hand-off over a self-healing WebSocket (auto-reconnect with token refresh + backoff). HLS fallback ready.
- ⏺️ **Recording pipeline** — auto-record → ffmpeg remux → RustFS → time-synced chat replay, with per-tenant retention janitors.
- 📚 **Courses & content** — modules, lessons (rich-text / video / file-bundle / live-session), drag-reorder builder, enrollment via codes **and** email invites.
- 📝 **Assignments → submissions → grading** — text + file submissions, numeric / pass-fail grading, instant or held release, course-scoped RBAC.
- 📊 **Attendance & analytics** — durable attendance (join/leave + session-end reconciliation) and org / per-course dashboards (KPIs + breakdowns).
- 👪 **Parent role** — strictly read-only dashboards of a linked child's released grades, attendance, and schedule.
- 💳 **Billing (Stripe)** — per-tenant subscriptions, usage-on-read, soft-cap prompts, signed idempotent webhooks — all on a mockable seam that runs without live keys. **Institutions hold the subscription; teachers/students are seats under it**, with seat-cap enforcement.
- 🛡️ **Admin & platform consoles** — org-admin member/role/branding management + audit log; Elementors platform super-admin for cross-tenant provisioning & suspension.
- 🔔 **Notifications** — in-app bell, transactional email (Resend), and FCM web push (service worker) on a unified, preference-aware engine.
- 🎨 **Per-tenant branding**, ⌘K **command palette**, **pg_trgm search**, and a guided **onboarding wizard**.
- 🔒 **Security posture** — Postgres Row-Level Security on every tenant table, JWT-gated media, HTML-sanitised user content, locked CORS + security headers.

---

## Architecture

```
                         ┌──────────────────────────── Clients (one Dioxus codebase) ───────────────────────────┐
                         │   shell-web (WASM)        shell-desktop (WebView)        shell-mobile (iOS/Android)    │
                         └───────────────────────────────────────┬───────────────────────────────────────────────┘
                                       HTTPS / WSS  (Firebase ID token, or native Firebase REST)
                                                                  │
            ┌─────────────────────────────────────────────────────┴───────────────────────────────────────────┐
            │                                   Rust + Axum API  (REST + WebSocket)                              │
            │  auth(JWKS+JIT) · courses · live-room realtime · recordings · assignments · attendance · billing   │
            │  notifications · admin · platform · search · branding · parent · MediaMTX auth/webhook · Stripe wh  │
            └──┬───────────────┬───────────────────┬──────────────────┬───────────────────┬────────────────────┘
               │               │                   │                  │                   │
        ┌──────┴─────┐  ┌──────┴──────┐    ┌────────┴───────┐  ┌───────┴──────┐   ┌────────┴────────┐
        │ PostgreSQL │  │   Redis     │    │    RustFS (S3) │  │   MediaMTX   │   │ External SaaS   │
        │  (RLS, all │  │ presence /  │    │ recordings /   │  │ WebRTC/WHIP/ │   │ Firebase · Stripe│
        │  app data) │  │ chat pub/sub│    │ uploads/assets │  │ WHEP · HLS   │   │ Resend · FCM    │
        └────────────┘  └─────────────┘    └────────────────┘  └──────────────┘   └─────────────────┘
```

**Boundaries that matter:** Firebase verifies identity only (JIT-provisions a Postgres `users` row on first token); MediaMTX is *only* a media router (all authz lives in the API); PostgreSQL is the source of truth with Row-Level Security per tenant.

### Tech stack

| Layer | Technology |
|---|---|
| Client UI | Dioxus 0.7 (WASM / WebView / native) + [dioxus-kinetics](https://github.com/ChiranjibChaudhuri/dioxus-kinetics) |
| API | Rust + Axum (REST + tungstenite WebSocket) |
| Database | PostgreSQL 16 (Row-Level Security, `sqlx`) |
| Cache / realtime | Redis 7 (presence, chat pub/sub, rate limits) — `fred` |
| Object storage | RustFS (S3-compatible) — `aws-sdk-s3` |
| Media plane | MediaMTX (WebRTC / WHIP / WHEP / HLS, RS256 viewer JWTs) |
| Identity | Firebase Auth (web JS SDK + native REST) |
| Billing / email / push | Stripe · Resend · FCM (all mockable) |
| Deploy | Docker Compose / Dokploy + Traefik |

---

## Monorepo layout

```
crates/
  core-types/        shared DTOs, errors, RBAC enums (client + server)
  api-client/        HTTP/WS client primitives
  design-system/     "Elite Academy" tokens + components + kinetics wrapper (kinetics_ui, KineticsStyles)
  platform-bridge/   PlatformBridge trait — WebBridge (wasm) + NativeBridge (desktop/mobile Firebase REST)
  features-auth/     login / signup / forgot
  features-courses/  the product UI: dashboard, courses, live room, assignments, analytics, billing, parent, …
  shell-web/         web shell (WASM) + routes + static assets (also reused by desktop)
  shell-desktop/     desktop shell (launches shell-web::App in a WebView)
  shell-mobile/      mobile shell (iOS/Android, native auth bootstrap)
  backend/           Axum API: handlers/ services/ db/ auth/ storage/ + tests
tools/
  aulalite-admin/    operator CLI
migrations/          forward-only SQL migrations (run automatically on API boot)
docs/superpowers/    specs, phase plans, and exit checklists
```

---

## Getting started

### Prerequisites

- Rust (stable, 2021 edition) + `cargo`
- The [Dioxus CLI](https://dioxuslabs.com/learn/0.7/getting_started/) — `cargo binstall dioxus-cli` (provides `dx`)
- Docker + Docker Compose (for Postgres / Redis / RustFS / MediaMTX) — or local equivalents
- `ffmpeg` on `PATH` (recording remux)

### 1. Bring up infrastructure

```bash
docker compose up -d        # postgres, redis, rustfs, mediamtx
```

### 2. Run the API

Configure the backend via environment variables (see the table below), then:

```bash
cargo run -p backend        # migrations run automatically on boot; listens on $BIND_ADDR (default 0.0.0.0:8080)
```

### 3. Run a client

```bash
dx serve --package shell-web                         # web (WASM) — http://localhost:8080 by default
dx serve --package shell-desktop --platform desktop  # desktop (WebView)
dx serve --package shell-mobile  --platform android  # or ios
```

> The web shell reads its Firebase config from `crates/shell-web/index.html`. Native shells read `FIREBASE_WEB_API_KEY` + `AULALITE_API_BASE_URL` from the environment.

### Key environment variables

| Group | Variables |
|---|---|
| Core | `APP_ENV` (`production` hardens secret checks) · `APP_ORIGIN` · `BIND_ADDR` · `DATABASE_URL` · `REDIS_URL` |
| Firebase | `FIREBASE_PROJECT_ID` · `FIREBASE_TOKEN_ISSUER` · `FIREBASE_JWKS_URL` · `FIREBASE_WEB_API_KEY` |
| Storage (RustFS/S3) | `S3_ENDPOINT_URL` · `S3_REGION` · `S3_BUCKET` · `AWS_ACCESS_KEY_ID` · `AWS_SECRET_ACCESS_KEY` |
| Media (MediaMTX) | `MEDIAMTX_HTTP_URL` · `MEDIAMTX_PUBLIC_WEBRTC_URL` · `MEDIAMTX_PUBLIC_HLS_URL` · `MEDIAMTX_AUTH_SHARED_HEADER` · `JWT_RS256_PRIVATE_KEY_PEM` · `RECORDINGS_DIR` |
| Billing (Stripe) | `STRIPE_SECRET_KEY` · `STRIPE_WEBHOOK_SECRET` · `STRIPE_SUCCESS_URL` · `STRIPE_CANCEL_URL` |
| Notifications | `RESEND_API_KEY` · `RESEND_FROM` · `FCM_PROJECT_ID` · `FCM_ACCESS_TOKEN` (+ `__AULALITE_FCM_VAPID_KEY__` in `index.html`) |
| Retention | `LIVE_ROOM_CHAT_RETENTION_DAYS` · `LIVE_ROOM_RECORDING_RETENTION_DAYS` |
| Native client | `AULALITE_API_BASE_URL` (default `http://localhost:8080`) |

Outside `APP_ENV=production`, missing media/billing/email secrets fall back to ephemeral keys or **mock** implementations so the stack runs locally without external accounts. In production those checks **hard-fail** by design.

---

## Database & migrations

All schema lives in `migrations/` as forward-only, timestamp-ordered SQL. The API applies any pending migrations on boot (`backend::db::run_migrations`). Every tenant-scoped table carries `tenant_id` with **FORCE ROW LEVEL SECURITY**; for production, point `DATABASE_URL` at the non-bypass `aulalite_app` role (see `migrations/20260517000020_app_role.sql`) so RLS is enforced at the database.

---

## Testing

```bash
cargo test --workspace                 # unit + SSR (no external services needed)
cargo check -p shell-web --target wasm32-unknown-unknown   # verify the web build
```

- **Unit / SSR** tests run anywhere (design-system, features, backend pure logic).
- **Integration** tests (`crates/backend/tests/`) exercise real RLS / cross-tenant / billing-webhook / attendance flows and require a live PostgreSQL (`DATABASE_URL`).
- **E2E** uses Playwright against the running web app.

---

## Multi-tenant & seat model

- A **tenant = an institution / coaching centre.** Everything is tenant-scoped via RLS.
- The **org-admin holds one subscription** (`subscriptions` is keyed by `tenant_id` — *Customer = Tenant*).
- Teachers, TAs, students, and parents are **`tenant_memberships` (seats)** under that single plan; `plan.included_seats` is the cap.
- Adding a member past the cap is blocked (with an upgrade prompt) when `overage_behavior = 'block'`; pending invites count as reserved seats.

### Roles

| Role | Capability (summary) |
|---|---|
| Platform admin (Elementors) | Cross-tenant provisioning, suspension, break-glass |
| Org admin | Tenant settings, branding, billing, members, roles, audit |
| Teacher | Own/assigned courses: content, live classes, assignments, grading |
| TA | Assist on assigned courses (moderation, grading) |
| Student | Enrolled courses: attend, submit, view released grades |
| Parent | Read-only: linked child's grades, attendance, schedule |

---

## Deployment

A single Docker Compose stack (Postgres · Redis · RustFS · MediaMTX · API · web) deploys to **Dokploy** behind **Traefik** (auto-TLS for `app.*` and `media.*`). MediaMTX runs with host networking for WebRTC UDP/TCP; only its HLS + API HTTP routes sit behind Traefik. Deploys are gated by CI (`cargo fmt` → `clippy -D warnings` → tests) and a health-check rollback.

---

## Status & roadmap

Phases 0 → 1 (the live-class vertical slice) plus the full SaaS surface — billing, admin & platform consoles, analytics, attendance, parent role, notifications, branding, search, onboarding, command palette, and native auth — are implemented and compiling on both web and native targets. Remaining work is operational hardening: live-stack integration/E2E runs, real Stripe/FCM/Resend keys, OS-keychain token storage on mobile, and a load-tested HLS-fallback path at 50–100 concurrent viewers.

---

## Credits & license

- UI library: [**dioxus-kinetics**](https://github.com/ChiranjibChaudhuri/dioxus-kinetics)
- Typefaces: **Source Serif 4** (display) + **Inter** (body) — self-hosted (SIL OFL)
- AI-assisted study is a **separate** Elementors system, intentionally not embedded here.

**Proprietary** — © Elementors. All rights reserved.
