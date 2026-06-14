// AulaLite PWA service worker — app-shell precache + offline navigation
// fallback + a runtime static-asset cache. Lives at the origin root so its
// scope is "/" (the whole app).
//
// Coexistence with Firebase Cloud Messaging: FCM registers its OWN worker
// (/firebase-messaging-sw.js) on demand (see fcm-bridge.js). This worker never
// touches push/notifications and explicitly bypasses the FCM worker URL and
// the Firebase CDN, so the two registrations don't fight over those requests.
//
// Caching policy (privacy-first for a multi-tenant LMS):
//   * Navigations (HTML)   -> network-first, fall back to the cached app shell
//                             ("/") when offline. Keeps SPA deep links working
//                             offline (the client router resolves the path).
//   * Static GET assets    -> cache-first, then network; successful responses
//                             are added to a runtime cache (stale-while-ish).
//   * /v1/ API calls       -> ALWAYS network; NEVER cached. These are
//                             tenant-scoped + auth'd; caching them would leak
//                             data across sessions/tenants. (Also skip anything
//                             carrying an Authorization header.)
//
// Bump CACHE_VERSION whenever the precache list or strategy changes so old
// caches are reclaimed on activate.
/* eslint-disable no-undef */

const CACHE_VERSION = "aulalite-v1";
const SHELL_CACHE = `${CACHE_VERSION}-shell`;
const RUNTIME_CACHE = `${CACHE_VERSION}-runtime`;

// Stable, content-addressable-ish app-shell assets. The WASM/JS bundle is
// content-hashed by the build, so it is NOT listed here — it is picked up by
// the runtime cache-first handler on first load instead. "/" is precached so
// offline navigations have a shell to boot the SPA from.
const PRECACHE_URLS = [
  "/",
  "/manifest.webmanifest",
  "/assets/tokens.css",
  "/assets/components.css",
  "/assets/brand/aulalite-mark.svg",
  "/assets/brand/aulalite-wordmark.svg",
  "/assets/fonts/Inter-Variable.woff2",
  "/assets/fonts/SourceSerif4-Variable.woff2",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches.open(SHELL_CACHE).then((cache) =>
      // Best-effort precache: a single missing asset must not abort install.
      Promise.allSettled(
        PRECACHE_URLS.map((url) =>
          cache.add(new Request(url, { cache: "reload" }))
        )
      )
    )
  );
  // Activate this worker immediately on first install.
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      // Drop caches from previous versions.
      const keys = await caches.keys();
      await Promise.all(
        keys
          .filter(
            (key) =>
              key !== SHELL_CACHE &&
              key !== RUNTIME_CACHE &&
              key.startsWith("aulalite-")
          )
          .map((key) => caches.delete(key))
      );
      await self.clients.claim();
    })()
  );
});

// Should this request be served from / written to the cache at all?
function isCacheableAsset(url) {
  if (url.origin !== self.location.origin) return false;
  // Never cache the API surface — tenant-scoped + auth'd.
  if (url.pathname.startsWith("/v1/")) return false;
  // Leave the FCM background worker to Firebase.
  if (url.pathname === "/firebase-messaging-sw.js") return false;
  return true;
}

self.addEventListener("fetch", (event) => {
  const req = event.request;

  // Only GET is cacheable; everything else (POST/PUT/PATCH/DELETE) goes
  // straight to the network.
  if (req.method !== "GET") return;

  const url = new URL(req.url);

  // Cross-origin (fonts CDN, Firebase, gstatic, MinIO, etc.): don't intercept.
  if (url.origin !== self.location.origin) return;

  // API: network-only, never cached. If a request slipped through carrying an
  // Authorization header, also refuse to cache it.
  if (url.pathname.startsWith("/v1/") || req.headers.has("authorization")) {
    return; // default network handling
  }

  // Navigations: network-first with an offline app-shell fallback.
  if (req.mode === "navigate") {
    event.respondWith(
      fetch(req)
        .then((res) => {
          // Keep the shell ("/") fresh for offline boots.
          if (res && res.ok) {
            const copy = res.clone();
            caches.open(SHELL_CACHE).then((cache) => cache.put("/", copy));
          }
          return res;
        })
        .catch(async () => {
          const cache = await caches.open(SHELL_CACHE);
          const shell = await cache.match("/");
          return (
            shell ||
            new Response(
              "<!doctype html><title>Offline</title><h1>You're offline</h1>",
              { headers: { "Content-Type": "text/html; charset=utf-8" } }
            )
          );
        })
    );
    return;
  }

  // Static assets: cache-first, then network (and populate the runtime cache).
  if (isCacheableAsset(url)) {
    event.respondWith(
      caches.match(req).then((cached) => {
        if (cached) return cached;
        return fetch(req).then((res) => {
          if (res && res.ok && res.type === "basic") {
            const copy = res.clone();
            caches.open(RUNTIME_CACHE).then((cache) => cache.put(req, copy));
          }
          return res;
        });
      })
    );
  }
});
