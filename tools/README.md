# Local Verification Tools

## design_system_smoke.spec.js

Playwright smoke spec for the design-system kitchen sink (`/dev/components`,
debug builds only). Start the shell-web dev server, then run:

```powershell
$env:DS_KITCHEN_URL = "http://localhost:8080"
npx playwright test tools/design_system_smoke.spec.js
```

## aulalite-admin

Operator CLI for schema-owner provisioning (`MIGRATION_DATABASE_URL` must point
at the owner role). See `cargo run -p aulalite-admin -- --help`.

## Removed: real-stack demo walkthroughs

`ui-real-stack.spec.js`, `ui-write-flows.spec.js` and `run-ui-check.ps1` were
removed together with the demo seed (`/v1/dev/audit-seed`) and the local-login
mock authentication they depended on. End-to-end checks now sign in with real
Firebase accounts against an isolated stack; see
`docs/superpowers/plans/2026-11-04-resonance-organization-enrollment.md`
(Task 13).
