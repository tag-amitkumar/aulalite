# AulaLite Smart ERP + LMS — Further Development Roadmap

**Date:** September 2026 · **Basis:** parallel internet research (10+ LMS + 10+ ERP/SIS sources, competitor intel) + AulaLite's current Rust Axum+Dioxus footprint (live WebRTC, courses/quizzes, campuses→batches, admissions CRM, fees/finance, HR, timetable, exams/report-cards, library/transport/hostel/inventory, circulars/grievances, UDISE/AISHE builders).

2026 consensus: AI in education went from **pilot to baseline expectation**. Leaders converge on one playbook:

> **Generate → Tutor → Grade + Feedback → Predict → Summarize → Prove**, all human-in-the-loop, provider-agnostic (OpenAI/Azure/Anthropic/local), tenant-scoped, audit-logged.

Rule for AulaLite: **do not build your own LLM, detector, or solver core.** Build the Rust gateway + RAG + workflow + audit; integrate best-of-breed models/services behind it (Moodle AI Subsystem pattern).

---

## 1. Smart LMS features (tutoring centres + schools)

| # | Feature | Who proves it (2026) | Value | Build |
|---|---|---|---|---|
| L1 | Course-grounded AI tutor (RAG over syllabus/PDFs, citations, Socratic mode, teacher doubt queue) | D2L Lumi Tutor (2M+ learners), Canvas+Khanmigo, Blackboard AI Conversation (317k users), Moodle AI Subsystem (BYO provider) | Tutoring ★★★ (10pm doubt engine = retention); Schools ★★ | M: `pgvector` chunks + LLM gateway + Axum SSE → Dioxus |
| L2 | Auto-quiz/assignment generation from docs (Bloom levels, editable before publish) | Blackboard Knowledge Checks (Mar 2026), Canvas IgniteAI Question Authoring, D2L Lumi Quiz, HKU Moodle generators | Universal quick win; mocks from NCERT PDFs | S: reuse `quizzes` schema + JSON-schema LLM job |
| L3 | Rubric auto-grading + formative feedback (teacher assigns final grade) | Teams Assignments AI feedback (Jun 2026), Blackboard AVA Assisted Feedback, Canvas TimelyGrader | Check 100 copies overnight; consistency across sections | M: rubric JSON + confidence + override audit |
| L4 | Plagiarism + AI-content detection | Turnitin (AIW-2/AIR-1), Compilatio LTI/API | Schools/universities ★★★; tutoring ★★ | S integrate / L build → **integrate** via LTI 1.3 |
| L5 | Adaptive paths (diagnostic → remedial/accelerated) | Rise Up Adaptive (2025), D2L Lumi Learner Mode + Remix (2026) | Premium JEE/NEET plans; NEP competency progression | L: start rule-based branching, evolve to BKT/IRT |
| L6 | At-risk prediction + nudges (attendance + grades + LMS activity) | D2L Lumi Insights, Zoho flags; JLA 2025 AUC >0.8 | Top retention lever for both segments | M: SQL rules → XGBoost nightly; SHAP-style reasons |
| L7 | Live-class AI (captions → summary/chapters/action items/study guide) | Zoom AI Companion 3.0 Edu (LTI, 30+ langs), UCLA Bruin Learn (Jun 2026) | Absent recap + parent WhatsApp summary | M: recording → Whisper sidecar → LLM → S3 + `tsvector` |
| L8 | Engagement analytics + proctoring | Zoom analytics, iTutor 5-layer, Moodle ProctorLink | Proof-of-attention; exam integrity | L → integrate; biometric = highest DPDP risk |
| L9 | Next-best content recommendation | Docebo, Absorb, Litmos AI Playlist | Cross-sell packs; auto-remediation | M: `pgvector` cosine + tag fallback |
| L10 | Skills/CO-PO mapping + gap dashboard | Zoho auto CO/PO, D2L Lumi Outcome, Cornerstone Skills Graph | Colleges: NAAC/NBA must-have | M: taxonomy + LLM tagger + export |
| L11 | Microlearning + spaced repetition + gamification | TalentCards/Axonify/5Mins; ATD 2025: 93% orgs use microlearning | Daily bursts/streaks; homework compliance | S-M: card lesson type + SM-2 scheduler + points |
| L12 | Offline-first mobile + low-bandwidth | TalentLMS/iSpring/SC offline apps, Moodle App | Tier-2/3 + hostel/bus routes | M-L: PWA + SQLite sync queue |
| L13 | Accessibility AI (captions, PDF tagging, alt-text, TTS) | Blackboard Ally auto-tagging (2026), D2L captions + 60 langs, Canvas translations | WCAG/RPwD compliance + goodwill | S-M: Whisper + NMT + vision alt-text |
| L14 | NL analytics ("fee defaulters with <60% attendance?") | Moodle LionAI Reports, Docebo/Litmos dashboards | Owner/trustee KPIs in one view | S-M: text-to-SQL on allow-listed views + RLS |
| L15 | Multilingual + voice tutoring (Hindi/Tamil/Telugu/…) | Zoho 22 langs, iTutor 12-lang voice, D2L 60+ lang | Bharat moat; NEP mandate | M: Bhashini/Azure + Whisper + cached translations |

Key sources: D2L Lumi (d2l.com/lumi, Fusion 2026), Canvas IgniteAI (Brown/Montclair Spring 2026 pilots), Blackboard Mar/Jul 2026 releases (blackboard.com), Moodle AI Subsystem (moodle.com/solutions/moodle-and-ai), Zoom AI Companion Edu (news.zoom.com), Teams AI grading (Jun 2026), Turnitin AI features, Zoho Classes 2.0 (Jul 2026), JLA at-risk study, arXiv adaptive review (2512.18383).

---

## 2. Smart ERP features (multi-campus leverage)

| # | Feature | Who proves it | Value | Build |
|---|---|---|---|---|
| E1 | Enrolment/melt forecasting (P(enrol), seat-fill bands) | INTO melt model (70+ signals, 50k apps), Ivy Tech 88% acc, Ellucian fraud+retention | Counsellor allocation; cut melt 5–15pp | M: Postgres features + GBM batch |
| E2 | Dropout early warning (attendance + grades + fees + LMS) | Jenzabar Retention Suite, Ellucian at-risk | Standardized intervention SOP | M: rules → ML, case queue |
| E3 | Fee-defaulter PTP + dunning automation (WhatsApp+UPI) | Pathshala/Edoovi/MCB (40–50% clear in 2 wks), SchoolDeck 3-stage dunning | Cut 45–60-day cycles; campus heatmap | S rules → M model |
| E4 | Timetable auto-scheduling (CP-SAT + NL constraints) | OR-Tools CP-SAT + Gemini parsers (2025–26 papers), KAIROS OSS | Days of spreadsheets → minutes | L: OR-Tools sidecar, Rust orchestrates |
| E5 | Workload balancing + substitute ranking | Schoolites (2026 agent) | Equity + instant cover | S: Postgres scoring |
| E6 | Route optimization + live GPS + parent ETA | Pathshala (15–25% fuel), SchoolDeck AIS-140/NavIC + RFID | Safety + trust + RTO/CBSE reports | M: VRP heuristic + GPS ingest |
| E7 | Grievance triage + circulars RAG assistant | Jenzabar chatbot (800 hrs/mo saved), PowerBuddy, Ken42 KAI | SLA compliance; front-desk relief | M: classifier + pgvector RAG, human approve |
| E8 | Parent engagement scoring + WhatsApp automation | ClassCare/Imbibe BSP (98% reads, 3× conversion) | Re-engage before churn | S: BSP + templates + weighted score |
| E9 | HR attrition signals | Whitespace (no named K-12 product) | Retain teachers; plan cover hiring | M: rules + light model |
| E10 | Inventory/library demand forecasting | Whitespace (voucher-sync only today) | Cut stockout/overstock; bulk leverage | S rules → M SARIMA |
| E11 | Multi-campus BI + Talk-to-Data + UDISE/AISHE autopilot | Jenzabar AI Assist, PowerBuddy Talk-to-Data, Ellucian Insights | Kill Excel consolidation; audit-ready | M: marts + constrained NL2SQL + export |
| E12 | Admission doc OCR + verification (DigiLocker) | Ellucian transcript/fraud (2026), INTO 50k-app pipeline | Kill peak-season backlog; fraud cut | M: OCR + human review queue |
| E13 | Audit/compliance autopilot (DPDP + fees + CBSE) | Edoovi period-lock + OTP, SchoolDeck OTP + Tally | Inspection confidence; fraud cut | S: hash-chained logs + locks + registry |
| E14 | Family AI assistant (WhatsApp-first "ask about my child") | PowerBuddy Engagement, Jessica AI, Schoolites | Deflect queries; lift CSAT | M: SIS-grounded RAG, strict parent→child auth |

Market: SIS USD 8–21B (2026), 13–16% CAGR; cloud 62–72% of new; analytics/compliance fastest (~16.4%). Ellucian Student (Apr 2026, AI-native, Knowledge Graph 10k workflows, no per-seat AI metering); PowerSchool PowerBuddy (3,000+ schools); Jenzabar AI Assist + retention.

DPDP Act 2023 (enforcement May 2027) red lines: Sec 9 — no tracking/behavioural monitoring/targeted ads to <18 even with consent; verifiable parental consent; 72-hr breach notice; penalties to ₹200–250cr. Before any AI on minors: consent service (itemized, withdraw-easy), purpose registry, vendor DPAs, retention/erasure scheduler, DPIA for biometrics/GPS/profiling, India residency, no external-LLM training on student data.

---

## 3. Competitor white-space (where AulaLite wins)

1. **Low-bandwidth offline-first live class + auto-notes** — audio-first Opus (<100kbps) + on-device Whisper queue → transcript/summary/flashcards built-in. No India ERP ships this natively.
2. **DPDP-ready + India residency by default** — RLS tenancy + field encryption + audit + BYOK + on-prem option; market as `DPDP-ready + UDISE-safe`.
3. **Vernacular AI + NEP mother-tongue** — Hindi/Hinglish/Tamil/Telugu/Bengali/Marathi ASR + summaries + WhatsApp, code-mix aware; teacher speaks Hindi → auto rubric + English report.
4. **Truly unified LMS+ERP** — one student ID (APAAR/PEN-linked), one txn from admission → timetable → attendance → gradebook → fees → payroll → transport. Rust economics (<50MB/tenant) serve 50-student tuitions and 50k chains on one codebase.
5. **NEP/UDISE+/APAAR/HPC out-of-box** — one-click DCF export + validation, APAAR bulk import, auto 360° HPC, 5+3+3+4 promotion rules, PM-SHRI/KVS/NVS templates. US players have zero UDISE concept.
6. **WhatsApp-first + UPI-native** — fee link → UPI intent → receipt + ledger reconcile; attendance/result bots; Hindi voice notes.
7. **Transparent pricing** — publish like Fedena ($999–1,699/yr unlimited) but India slabs (₹60–150/student/yr all-in) vs Entab Year-1 ₹3–10L quote-only.

Integration must-haves (tender eligibility): **LTI 1.3 Advantage** (Platform + Tool, AGS/Deep-Link/NRPS), **OneRoster 1.1/1.2**, OpenAPI + webhooks + OAuth2/OIDC (Google/Microsoft/Clever/DigiLocker), **UDISE+/APAAR/HPC**, Razorpay/PayU/Cashfree UPI + Tally/GST, **WhatsApp Business Cloud API** + SMS fallback, Zoom/Meet/BBB LTI + recording ingest, biometric/RFID/QR + GPS.

---

## 4. Phased build plan for AulaLite

**P0 — trust + cash (S complexity, proven India ROI):** WhatsApp event automation (E8) → fee dunning rules + UPI links (E3) → audit/period-lock/OTP + consent registry (E13) → multi-campus BI + UDISE export hardening (E11) → auto-quiz from docs (L2) → micro-cards + streaks (L11).
**P1 — differentiate (M):** grounded tutor via `pgvector` + gateway (L1) → rubric feedback (L3) → WebRTC transcription/summary (L7) → CO/PO mapping (L10) → Hindi+regional pack (L15) → enrolment scoring (E1) → at-risk rules→ML (E2/L6) → grievance triage (E7) → doc OCR (E12).
**P2 — optimize/moat (M/L, needs data scale):** timetable solver sidecar (E4) → workload/substitute (E5) → route opt + GPS ingest (E6) → inventory forecast (E10) → HR signals (E9) → family assistant (E14) → recommendations (L9) → adaptive paths (L5) → NL analytics (L14) → accessibility pack (L13) → offline-first (L12).
**Integrate, don't build:** plagiarism/AI-detection (L4: Turnitin/Compilatio LTI), proctoring (L8 vendor), solver core (OR-Tools), OCR engine, GPS hardware.

**Cross-cutting first:** one `ai_gateway` Rust service — provider switch (OpenAI/Azure/Ollama), per-tenant keys + cost caps, PII redaction/tokenization, prompt/audit log, feature flags per institute/role, closed-loop (no training on student data), eval harness per feature.

**Suggested next sprint:** L2 auto-quiz MVP (backend job + review UI + 3 pilot PDFs) in parallel with E8 WhatsApp fee-reminder MVP (template + UPI link + reconcile) — both S, both demoable to tutoring centres and schools, both feed the data flywheel for P1 models.
