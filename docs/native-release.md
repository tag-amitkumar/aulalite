# Native application release status

The desktop and mobile entry points mount the same typed route graph as the web
client, use native Dioxus renderers, load the shared visual system, authenticate
through Firebase Identity Toolkit, and persist credentials through operating-
system secure storage. They are functional implementation baselines for staged
native testing, not finalized or signed store releases.

## What is release-ready in code

- Desktop and mobile use `shell_web::App`; route and role behavior no longer
  diverge between shells.
- Ordinary internal links are forwarded to the Dioxus router on native WebViews
  while modified, external, download, fragment, and targeted links retain their
  normal semantics.
- Native sign-out clears the renderer credential store and live application
  contexts, plus only that verified user's offline cache. Workspace choices
  persist outside the process; switching refreshes the authenticated user
  context and remounts workspace-scoped resources.
- The native WebViews embed the shared CSS. Both Dioxus bundle configurations
  package `shell-web/public`, including the four self-hosted fonts, AulaLite
  mark, academy imagery, and other runtime assets referenced by that CSS.
- Firebase/API responses are bounded and sanitized, requests have timeouts, and
  release configuration rejects plaintext API origins. Credentials default to
  Windows Credential Manager, Apple Keychain, Linux Secret Service, or Android
  secure storage. The plaintext development file store is rejected in release
  builds.
- Native course reads use a bounded 64 MiB, backend-verified user/workspace
  partitioned cache: 15 minutes fresh and up to seven days stale only when the
  network/server is unavailable **after identity has been verified in the same
  running session**. Cold-start offline bootstrap is not implemented, so the
  app does not claim offline sign-in after a restart. Billing, authentication,
  roles, admin data,
  grades, submissions, attendance, notifications, exports, and all mutations
  remain online-only. No mutation is queued until its backend endpoint has an
  idempotency and conflict contract.
- Android cache, preferences, development-store paths, and app-private exports
  resolve from `Context.getCacheDir()` / `Context.getFilesDir()` rather than a
  desktop-style `HOME`. Android release acceptance must still verify cold/warm
  startup, write/read, cache eviction, upgrade, and uninstall behavior on a
  physical device.
- The shared file input now uses Dioxus `FileData`. Desktop and Android WebView
  file choosers stream selected bytes to presigned storage with progress rather
  than buffering the full file. Windows/macOS/Linux exports use an OS save
  dialog. Android/iOS write a bounded app-private export and can invoke a host
  share-sheet adapter when one is installed.
- Billing checkout/portal URLs open in the system browser and are restricted to
  configured Stripe hosts. Learning-content and SSO browser handoffs have
  separate host allowlists.
- SSO/LTI callback URLs are length-bounded, host/scheme checked, open-redirect
  checked, queued across native activation, stored in the OS credential store,
  and completed through `/v1/me`. Custom schemes and production App/Universal
  Link metadata are present.
- Mobile push has secure token persistence, old-token revocation on rotation,
  backend registration, permission/background metadata, and explicit
  unsupported/awaiting-host states. The Rust callback is ready for APNs/FCM
  glue; no Kotlin/Swift SDK adapter is installed yet.
- Sign-out starts a best-effort device-token DELETE while the bearer is still
  valid, clears the local raw token immediately, and never blocks navigation.
  If the device is offline the backend record can remain until provider/server
  invalidation; the Android/iOS host SDK adapter must also delete/rotate the OS
  token before this is considered a complete privacy guarantee.
- App metadata and multi-resolution PNG, ICO, and ICNS icons are present. CI
  checks both native host shells and the static-asset packaging contract.

## Platform configuration

Native shells load the repository `.env` for local development without
overwriting variables already supplied by the process:

```dotenv
FIREBASE_WEB_API_KEY=your-publishable-firebase-web-api-key
AULALITE_API_BASE_URL=http://localhost:8080
AULALITE_TOKEN_STORE=auto
AULALITE_APP_LINK_HOST=app.elementors.guru
AULALITE_BILLING_HOSTS=checkout.stripe.com,billing.stripe.com
AULALITE_CONTENT_HOSTS=app.elementors.guru,storage.elementors.guru
```

Android-emulator debug builds default to `http://10.0.2.2:8080`; other debug
targets default to `http://localhost:8080`. Every release build must receive a
bare `https://` API origin through its protected build environment; installed
release apps ignore runtime environment and `.env` overrides. Firebase's web
API key is publishable client configuration, not a server credential, but it
should still be managed per environment. Do not put Firebase service-account
JSON, Stripe secret keys, or other backend credentials in an app bundle.

Keep the Dioxus CLI exactly aligned with the workspace's Dioxus 0.7.9 pins; it
has not been downgraded. The product release order is web, Android, Windows,
then iOS. After the web release gate passes, build native candidates with:

```bash
cargo install dioxus-cli --version 0.7.9 --locked
dx bundle --package shell-mobile --platform android --release \
  --package-types aab --locked
# On a Windows signing runner:
dx bundle --package shell-desktop --platform windows --release \
  --features bundle --package-types nsis --locked
# On a macOS/Xcode signing runner:
dx bundle --package shell-mobile --platform ios \
  --target aarch64-apple-ios-sim --release --package-types ios --locked
```

The checked-in metadata targets Android 16 / API 36 (ahead of Google Play's
August 31, 2026 requirement), plus the minimum SDK, Windows WebView2 bootstrap
behavior, iOS deployment/associated-domain metadata,
notification/media permission descriptions, remote-notification background
mode, version, identifiers, and icons. Signing identities and secrets stay in
CI/store systems.

## Exact parity and verification status

The web/PWA is the first release-priority client and has a locally verified
production bundle. Its real-browser and staging acceptance gates still remain;
no client is described here as fully field-verified. “Implemented” below means
the repository path exists and is covered by focused checks; it does not mean a
signed artifact has passed real-device acceptance.

| Workflow | Implemented in repository | Still gated before release |
|---|---|---|
| Core auth, workspace/role routes, courses, schedules, assignments and admin | Shared route graph, native Firebase REST auth, secure credentials and workspace refresh | Android, Windows and iOS role-matrix E2E against staging |
| File pick/upload | Renderer-neutral chooser and streaming presigned upload with validation/progress | Large-file, cancellation, backgrounding and content-provider tests on physical Android/iOS devices |
| Export/download/save/share | Authenticated native export helper; desktop save dialogs; representative calendar, attendance, gradebook, privacy and recovery-code paths migrated | Install Android/iOS share-sheet host adapter; convert the tracked long-tail browser Blob/export call sites; verify scoped-storage behavior |
| Live classroom | Native WebView camera/microphone permission + prejoin/device selection, WHIP publish, WHEP/HLS playback, authenticated reconnecting room socket, chat/presence/hands/polls/breakouts, pointer-captured whiteboard drawing/text/shapes/cursors/export, and connection stats implemented in code | Staging TURN/TLS/CORS and codec verification; physical-device teacher/student sessions, permissions, Bluetooth/audio routing, stylus/touch, interruption/background tests. Clipboard/drop image insertion and background blur/virtual backdrops remain browser-only and are hidden on native. Desktop screen capture requires an OS/WebView `getDisplayMedia`; Android MediaProjection and iOS ReplayKit host adapters are not installed, so mobile screen share is capability-disabled. Mobile system PiP is likewise disabled pending a host adapter. |
| Push notifications | Permission/background metadata, secure rotation state, backend register/remove, explicit host callback and capability states | Install/configure Kotlin FCM and Swift APNs/FCM adapters; foreground/background/tap/rotation tests. Desktop push is explicitly unsupported |
| SSO/LTI/deep links | Strict parser/queue, secure callback session, route completion, scheme/App/Universal Link metadata, process-argument intake, and Tao URL-open events on desktop/iOS; external billing handoff is active | Publish `assetlinks.json` and AASA, configure IdP/LTI redirect URIs, install Android intent delivery into the Rust hook, verify warm/cold activation, and validate Windows installer protocol registration |
| Offline/cache/sync | Safe course reads use a bounded stable-principal cache with fresh/stale policy during same-process network degradation; sensitive reads/mutations fail online | Secure backend-verified cold-start identity bootstrap, product decision and backend idempotency/conflict support before any mutation queue, and airplane-mode device suite |

Remaining browser-only/native-gap inventory is intentionally tracked by search:
`rg 'cfg\(target_arch = "wasm32"\)' crates/features-courses/src crates/shell-web/src/routes`.
High-impact export paths are centralized now, but admin analytics/audit/files,
certificate, assignment and several route-specific Blob/download helpers still
need migration before “every workflow” parity can be claimed.

## Store and distribution gates

The repository cannot complete these external release gates by itself:

- Apple team, certificates, provisioning profiles, entitlements, privacy
  manifests, App Store Connect listing, TestFlight review, and notarization
  where applicable.
- Android package ownership, upload keystore, Play App Signing, permission/data
  safety declarations, Play Console listing, and closed-track device testing.
- Windows/macOS installer signing identities, notarization/smart-screen
  reputation, update channel, crash reporting, and installer smoke tests.
- Production API/Firebase projects, staging and production environment values,
  privacy policy/support URLs, screenshots, store copy, and release ownership.
- Android Digital Asset Links and Apple AASA hosting; production APNs/FCM SDK
  project files; the Android/iOS share-sheet adapter; IdP/LTI redirect approval.

Do not describe the apps as finalized until the browser-only workflows above
are either implemented or deliberately removed from the native product scope,
and signed artifacts pass real-device release-candidate testing.
