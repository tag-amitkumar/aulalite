// Route-level browser feature loader.
//
// Keep large, specialist dependencies out of the initial app shell. Rust calls
// these small stable functions only when the corresponding experience is
// mounted. A single promise is shared across callers so concurrent renders do
// not download or evaluate the same module twice.
(function () {
  "use strict";

  window.aula = window.aula || {};
  if (window.aula.features) return;

  let hlsModulePromise;
  const hlsPlayers = new Map();

  // Live-edge drift policy for HLS playback.
  //
  // A student on the HLS fallback must stay close to what the teacher is doing
  // now. `LIVE_DRIFT_LIMIT_S` is the point past which the lag is no longer a
  // buffering detail but a different lesson; `LIVE_EDGE_MARGIN_S` is how far
  // behind the edge playback resumes.
  //
  // Both must sit clear of where the transport itself holds the player.
  // Through the Cloudflare tunnel every request costs ~0.4s before a byte
  // arrives and a 1s segment takes ~0.9s to fetch, so a healthy player rides
  // ~4-5s behind the playlist edge (measured 4.4s). A 3s limit with a 1s
  // margin sat below that: once the watchdog woke it jumped the player to 1s
  // behind, the buffer ran dry before the next segment landed, and the video
  // froze for 2-3s — then drifted back past 3s and did it again, every
  // 10-20s for as long as the class ran. Correct only drift a healthy player
  // never reaches, and land where it naturally sits.
  const LIVE_DRIFT_LIMIT_S = 8;
  const LIVE_EDGE_MARGIN_S = 4;

  // Load the bundled hls.js.
  //
  // The vendored build is UMD, not an ES module: `import()` resolves with an
  // EMPTY namespace object, so `module.default` is undefined and every HLS
  // attach used to die as "HLS playback is unsupported in this browser" — with
  // the 400KB player sitting right there, already downloaded. A UMD bundle
  // publishes itself as a global, so accept the global, and fall back to a
  // classic <script> tag for builds that only install themselves that way.
  function loadViaScriptTag() {
    return new Promise((resolve, reject) => {
      const existing = document.querySelector('script[data-aula-hls="1"]');
      if (existing) {
        existing.addEventListener("load", () => resolve(window.Hls));
        existing.addEventListener("error", reject);
        return;
      }
      const el = document.createElement("script");
      el.src = "/vendor/hls.js";
      el.async = true;
      el.dataset.aulaHls = "1";
      el.onload = () => resolve(window.Hls);
      el.onerror = () => reject(new Error("failed to load /vendor/hls.js"));
      document.head.appendChild(el);
    });
  }

  function loadHlsModule() {
    if (!hlsModulePromise) {
      hlsModulePromise = import("/vendor/hls.js")
        .then((module) => (module && module.default) || window.Hls || globalThis.Hls)
        .catch(() => undefined)
        .then((Hls) => (Hls ? Hls : loadViaScriptTag()))
        .then((Hls) => {
          if (!Hls) throw new Error("hls.js did not expose a constructor");
          window.Hls = Hls;
          return Hls;
        })
        .catch((error) => {
          // Let a later reconnect retry a transient module fetch failure.
          hlsModulePromise = undefined;
          throw error;
        });
    }
    return hlsModulePromise;
  }

  // Players warmed up ahead of need, keyed by the <video> id they are for.
  //
  // A viewer still trying WebRTC loads the HLS playlists and the first
  // fragment here. Through the Cloudflare edge each of those is a sequential
  // round trip of 0.5-1s, so starting them only once WebRTC is given up on
  // left a remote student with several more seconds of black stage; warmed,
  // the switch adopts a player that already has its first picture in hand.
  // No media element is attached until then, so nothing plays or competes
  // with the WebRTC stream. Unclaimed players are dropped when WebRTC
  // connects, when the surface detaches, or after WARM_TTL_MS at the latest.
  const warmPlayers = new Map();
  const WARM_TTL_MS = 30000;

  function cancelHlsPrewarm(videoId) {
    const warm = warmPlayers.get(videoId);
    if (!warm) return;
    warmPlayers.delete(videoId);
    clearTimeout(warm.timer);
    if (warm.hls) {
      try { warm.hls.destroy(); } catch (_) { /* already gone */ }
    }
  }

  function prewarmHls(videoId, source) {
    if (!videoId || !source) return;
    // Native HLS (Safari/iOS) does not go through hls.js; nothing to warm.
    if (document.createElement("video").canPlayType("application/vnd.apple.mpegurl") === "probably") return;
    const existing = warmPlayers.get(videoId);
    if (existing && existing.source === source) return;
    cancelHlsPrewarm(videoId);
    const warm = { source, hls: null, failed: false };
    warm.timer = setTimeout(() => {
      if (warmPlayers.get(videoId) === warm) cancelHlsPrewarm(videoId);
    }, WARM_TTL_MS);
    warmPlayers.set(videoId, warm);
    loadHlsModule()
      .then((Hls) => {
        if (warmPlayers.get(videoId) !== warm || !Hls || !Hls.isSupported()) return;
        // `startFragPrefetch` fetches the first fragment before any media is
        // attached, so the switch starts from data already downloaded.
        const hls = new Hls(Object.assign(hlsConfig(), { startFragPrefetch: true }));
        // A warm player that hit a fatal error (a screen path with no share
        // yet answers 404) is never adopted; attachHls builds a fresh one.
        hls.on(Hls.Events.ERROR, (_evt, data) => { if (data && data.fatal) warm.failed = true; });
        warm.hls = hls;
        hls.loadSource(source);
      })
      .catch(() => { /* attachHls loads the module again */ });
  }

  // The surface is going away: drop its warm player too.
  function detachHls(videoId) {
    cancelHlsPrewarm(videoId);
    teardownPlayer(videoId);
  }

  // Stop the player currently driving a surface. attachHls calls this before
  // building a new one, so it must NOT touch the warm player it is about to
  // adopt.
  function teardownPlayer(videoId) {
    const current = hlsPlayers.get(videoId);
    if (!current) return;

    hlsPlayers.delete(videoId);
    if (current.hls) {
      current.hls.destroy();
    }

    // Release decoder/network resources when the live-room surface unmounts.
    const video = current.video;
    if (video && video.isConnected) {
      video.pause();
      video.removeAttribute("src");
      video.load();
    }
  }

  // Keep retrying a rebuild until it sticks. The attempt itself can fail — the
  // usual case is the network still being down — and if that failure did not
  // schedule the next try, one blip would strand the viewer permanently. The
  // chain only stops when the video element leaves the DOM (the live-room
  // surface unmounted) or an attach finally succeeds, so a class can sit
  // through an outage of any length and come back on its own.
  function scheduleReattach(videoId, source, attempt) {
    const delay = Math.min(1000 * Math.pow(2, attempt), 15000);
    setTimeout(() => {
      const el = document.getElementById(videoId);
      if (!(el instanceof HTMLVideoElement) || !el.isConnected) return;
      try { el.removeAttribute("src"); el.load(); } catch (_) { /* ignore */ }
      attachHls(videoId, source)
        .then((mode) => {
          // A resolved attach is not proof of a working player: it can return a
          // cached mode or bail out as "cancelled". Confirm something is really
          // driving this element, otherwise keep the retry chain alive — nothing
          // else is watching once the previous watchdog cleared itself.
          const entry = hlsPlayers.get(videoId);
          const live = entry && (entry.hls || entry.mode === "native");
          if (!live || mode === "cancelled") {
            scheduleReattach(videoId, source, attempt + 1);
          }
        })
        .catch(() => scheduleReattach(videoId, source, attempt + 1));
    }, delay);
  }

  // Start playback, falling back to muted if the browser refuses.
  //
  // The <video> carries `autoplay`, which browsers only honour unmuted when the
  // page has a user gesture behind it. A student who CLICKS "Join now" has one;
  // a student who opens the class link directly — a bookmark, a link shared in
  // chat, or just a refresh — does not. Their feed then sat paused at a handful
  // of decoded frames: a frozen picture, no audio, and no visible reason why.
  //
  // Muted autoplay is always permitted, so fall back to that: the lesson is
  // visible immediately and the viewer restores sound with one click on the
  // controls (no browser lets us skip that, by design).
  function startPlayback(video) {
    const attempt = () => {
      const p = video.play();
      if (p && typeof p.catch === "function") {
        p.catch((err) => {
          // Only the autoplay policy (NotAllowedError) is a reason to go
          // muted. A play() cut short because the element got a new source
          // (AbortError: this viewer being switched from WebRTC to HLS, or the
          // player rebuilding) says nothing about sound, and muting on it left
          // students outside the network watching a silent class after they
          // had clicked Join. The new source's own attempt starts playback.
          if (!err || err.name !== "NotAllowedError") return;
          video.muted = true;
          const retry = video.play();
          if (retry && typeof retry.catch === "function") retry.catch(() => {});
        });
      }
    };
    attempt();
    // Data can arrive after the first attempt; try again once it does.
    video.addEventListener("loadeddata", attempt, { once: true });
  }

  // Low-latency HLS needs partial segments delivered as they are produced.
  // That holds on a direct connection to MediaMTX, but not through a CDN or
  // tunnel, where blocking playlist reloads and parts arrive late. hls.js then
  // parks currentTime at a live edge whose media has not landed: measured
  // buffer went NEGATIVE (-14s, then -29s ahead of the buffered range), so the
  // player stalled, jumped forward, decoded nothing, and stalled again — the
  // choppiness. Targeting the ordinary live edge (a few whole segments back)
  // is what the transport can actually deliver. This is not extra buffering
  // for its own sake: it stops the player seeking past data that exists.
  // Sit ONE segment behind the edge, not three.
  //
  // MediaMTX serves LL-HLS (200ms parts) but closes a segment only on a
  // keyframe, so real segments run ~2s at the rates a teacher's camera
  // produces. At liveSyncDurationCount 3 that is ~6s of deliberate delay
  // before the playlist window (7 segments, ~14s) is even considered — which
  // is how a student ended up ~15s behind the teacher. One segment back is
  // still a whole segment of slack against jitter, and it keeps the class
  // inside a few seconds.
  //
  // `lowLatencyMode` stays off on purpose: with it on, hls.js chases the
  // part-level edge, and when a part is late it seeks past data that has not
  // arrived, stalls, and repeats — the choppiness this comment block
  // originally described. Lowering the sync distance gets the latency
  // budget without reintroducing that failure mode.
  function hlsConfig() {
    return {
      enableWorker: true,
      lowLatencyMode: false,
      liveSyncDurationCount: 1,
      liveMaxLatencyDurationCount: 4,
      // Recover rather than stall when the edge does drift out of reach.
      maxBufferHole: 0.5,
      nudgeMaxRetry: 10,
      backBufferLength: 30,
      maxBufferLength: 30,
    };
  }

  async function attachHls(videoId, source) {
    const video = document.getElementById(videoId);
    if (!(video instanceof HTMLVideoElement)) {
      throw new Error(`HLS video element not found: ${videoId}`);
    }
    if (!source) {
      throw new Error("HLS source is empty");
    }

    // Reuse an existing player only if it is actually healthy.
    //
    // This used to short-circuit on (same element, same source) alone, which
    // turned a stale entry into a permanent dead end: after a bad stall the map
    // still held an entry whose element and source matched, so every later
    // attach — including the recovery path's own — returned early and NEVER
    // rebuilt the player. The viewer sat at 0 fps with no audio while the
    // publisher was sending 30 fps cleanly. An errored element, or an attach
    // still stuck in "loading", must fall through to a fresh build.
    const existing = hlsPlayers.get(videoId);
    if (
      existing &&
      existing.video === video &&
      existing.source === source &&
      existing.mode !== "loading" &&
      !video.error
    ) {
      return existing.mode;
    }
    // Not detachHls: a warm player for this surface must survive to be adopted.
    teardownPlayer(videoId);

    // Safari and iOS have a more efficient native HLS pipeline; avoid loading
    // the JavaScript player entirely there.
    //
    // `canPlayType` returns "", "maybe" or "probably" — and Chromium answers
    // the truthy "maybe" for HLS even though desktop Chrome/Edge have no native
    // HLS demuxer at all. A plain truthiness check therefore sent every Chrome
    // and Edge viewer down this branch, where `video.src = <playlist>.m3u8`
    // fails with DEMUXER_ERROR_COULD_NOT_PARSE and hls.js is never loaded.
    // Only a definitive "probably" (what Safari/iOS report) means native HLS
    // really works.
    if (video.canPlayType("application/vnd.apple.mpegurl") === "probably") {
      video.src = source;
      video.load();
      startPlayback(video);
      hlsPlayers.set(videoId, { video, source, mode: "native" });
      return "native";
    }

    // Mark this request while the module downloads. If the component unmounts
    // or the source changes, its token is removed/replaced and we abort safely.
    const token = {};
    hlsPlayers.set(videoId, { video, source, mode: "loading", token });
    const Hls = await loadHlsModule();
    const pending = hlsPlayers.get(videoId);
    if (!pending || pending.token !== token) return "cancelled";
    if (!Hls || !Hls.isSupported()) {
      // hls.js needs Media Source Extensions. Where those are absent (iPhone
      // Safari) a merely "maybe" native HLS pipeline is still the best — and
      // only — option, so try it before giving up.
      if (video.canPlayType("application/vnd.apple.mpegurl")) {
        video.src = source;
        video.load();
        hlsPlayers.set(videoId, { video, source, mode: "native" });
        return "native";
      }
      hlsPlayers.delete(videoId);
      throw new Error("HLS playback is unsupported in this browser");
    }

    // Adopt the player warmed up while WebRTC was being tried (prewarmHls):
    // its playlists and first fragment are already here. Anything else (none
    // was warmed, a different source, or the warm-up failed) starts fresh.
    const warm = warmPlayers.get(videoId);
    let hls;
    let adopted = false;
    if (warm && warm.source === source && warm.hls && !warm.failed) {
      warmPlayers.delete(videoId);
      clearTimeout(warm.timer);
      hls = warm.hls;
      adopted = true;
    } else {
      cancelHlsPrewarm(videoId);
      hls = new Hls(hlsConfig());
    }
    // Without this, any fatal hls.js error is terminal: a student who loses
    // the network for a few seconds comes back to a permanently stalled player
    // (MEDIA_ERR_SRC_NOT_SUPPORTED) and has to reload the page. hls.js can
    // recover from both classes of fatal error, but only if asked to.
    // Rebuild the player from scratch. Some failures (a network drop long
    // enough that the live edge moves past the buffer) leave the media element
    // itself in MEDIA_ERR_SRC_NOT_SUPPORTED, which hls.recoverMediaError()
    // cannot clear — only a fresh instance attached to a clean element does.
    // Retries are unbounded on purpose: a live class must never be permanently
    // stranded by a transient network blip. Backoff is capped so a long outage
    // keeps retrying cheaply until the network returns.
    let reattaching = false;
    let awaitingStream = false;
    const reattach = () => {
      if (reattaching) return;
      reattaching = true;
      try { hls.destroy(); } catch (_) { /* already gone */ }
      hlsPlayers.delete(videoId);
      scheduleReattach(videoId, source, 0);
    };

    hls.on(Hls.Events.ERROR, (_evt, data) => {
      if (!data || !data.fatal) return;
      if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
        // 404 on the manifest is not a broken player — it means nothing is
        // publishing this path yet. The screen feed is the normal case: a
        // student joins, the screen surface attaches immediately, and the
        // teacher only starts sharing minutes later. Treat it as "not up yet"
        // and keep polling on a short fixed interval, otherwise hls.js spends
        // its retry budget in the first seconds and the share never appears
        // until something else happens to rebuild the player.
        var code = data.response && data.response.code;
        if (code === 404 || code === 412) {
          if (!awaitingStream) {
            awaitingStream = true;
            setTimeout(function () {
              awaitingStream = false;
              const entry = hlsPlayers.get(videoId);
              // Re-request the playlist itself. `startLoad()` only resumes a
              // player that already has one: after a failed manifest load it
              // did nothing, so a share that began after the student joined
              // appeared only when the stall watchdog rebuilt the player,
              // 30-45s later. A share that stops and restarts comes back as a
              // new stream, which also needs a fresh load.
              if (entry && entry.hls === hls && video.isConnected) hls.loadSource(source);
            }, 5000);
          }
          return;
        }
        // Reloading the playlist is usually enough; if the element has already
        // errored, only a rebuild will do.
        if (video.error) reattach(); else hls.startLoad();
        return;
      }
      if (data.type === Hls.ErrorTypes.MEDIA_ERROR && !video.error) {
        hls.recoverMediaError();
        return;
      }
      reattach();
    });

    // A stalled element that never raises an hls.js fatal error still needs
    // rescuing — watch the element's own error state too.
    video.addEventListener("error", () => { if (video.error) reattach(); });

    // Watchdog. Not every failure surfaces as a fatal hls.js error: a bad init
    // segment (the publisher changed resolution mid-stream), a silent buffer
    // append failure, or a network drop the player rides out can all leave the
    // element decoding nothing while hls.js still believes it is healthy. Poll
    // the one signal that cannot lie — whether playback time is advancing — and
    // rebuild if it is not. This is what makes a live class survive unattended.
    let lastTime = -1;
    let stalled = 0;
    let ticks = 0;
    const watchdog = setInterval(() => {
      const entry = hlsPlayers.get(videoId);
      if (!entry || entry.hls !== hls || !video.isConnected) {
        clearInterval(watchdog);
        return;
      }
      if (video.error) { clearInterval(watchdog); reattach(); return; }

      // Give a fresh player time to buffer before judging it. Without this the
      // watchdog started counting against a player that had not begun yet.
      if (++ticks <= 10) { lastTime = video.currentTime; return; }

      // Pull the player back toward the live edge when it has drifted.
      //
      // A live class is worthless if it silently becomes a recording. Any stall
      // — a decode hiccup, a thin buffer, a busy machine — leaves playback
      // behind the edge, and nothing brings it back: the gap is permanent and
      // every later stall adds to it. Measured on a real fallback viewer, that
      // compounding took a student from 3.6s behind to 60s behind inside two
      // minutes while the edge raced ahead. hls.js's own
      // `liveMaxLatencyDurationCount` did not act on it, because with a healthy
      // forward buffer it considers the player in sync.
      //
      // Seek only when the drift is large enough that the viewer has already
      // lost the thread of the lesson, and land slightly behind the edge rather
      // than exactly on it, so the jump does not immediately re-stall on data
      // that has not arrived. Small drifts are left alone: continuously nudging
      // playback is more distracting than a second of lag.
      if (!video.paused) {
        try {
          if (video.seekable && video.seekable.length) {
            const edge = video.seekable.end(video.seekable.length - 1);
            const behind = edge - video.currentTime;
            if (behind > LIVE_DRIFT_LIMIT_S) {
              video.currentTime = Math.max(0, edge - LIVE_EDGE_MARGIN_S);
              lastTime = video.currentTime;
              stalled = 0;
              return;
            }
          }
        } catch (_) { /* seekable can throw while the player rebuilds */ }
      }

      // Paused by the viewer is not a stall; don't fight a deliberate pause.
      if (video.paused) { lastTime = video.currentTime; stalled = 0; return; }

      if (video.currentTime > lastTime) { lastTime = video.currentTime; stalled = 0; return; }

      // No progress. Only treat it as dead when there is also nothing buffered
      // to play — a stall with data ahead is hls.js re-syncing, and it recovers
      // on its own.
      //
      // An earlier version rebuilt on "readyState < 2" alone after ~21s. That
      // fired against perfectly healthy streams whose buffer briefly ran thin,
      // and since each rebuild empties the buffer it re-armed itself: the player
      // was torn down roughly every 20s forever (frame counters resetting,
      // currentTime advancing ~1s per 10s) while the publisher sat at a clean
      // 30fps. Requiring no progress AND an empty buffer for 30s keeps the
      // genuine-failure recovery without fighting normal playback.
      var ahead = 0;
      try {
        if (video.buffered.length) {
          ahead = video.buffered.end(video.buffered.length - 1) - video.currentTime;
        }
      } catch (_) { /* treat as empty */ }
      if (ahead > 0.25) { stalled = 0; return; }
      if (++stalled >= 10) { clearInterval(watchdog); reattach(); }
    }, 3000);

    hlsPlayers.set(videoId, { video, source, mode: "hls.js", hls });
    if (!adopted) hls.loadSource(source);
    hls.attachMedia(video);
    startPlayback(video);
    return "hls.js";
  }

  window.aula.features = Object.freeze({ attachHls, detachHls, prewarmHls, cancelHlsPrewarm });
})();
