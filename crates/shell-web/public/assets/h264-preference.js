/* AulaLite — prefer H.264 for WebRTC video.
 *
 * MediaMTX can only package H.264/H.265 into fMP4 for HLS. When the browser
 * negotiates VP8 for the teacher's WHIP publish (Chromium's default ordering
 * often puts VP8 first), MediaMTX receives VP8 and its HLS muxer emits an
 * AUDIO-ONLY playlist — so every HLS viewer gets sound and a black frame.
 * HLS is the only transport that survives a Cloudflare Tunnel (WebRTC media is
 * UDP and cannot traverse it), so the publish has to be H.264 for remote
 * students to see anything.
 *
 * Reordering the transceiver's codec preferences is the standards-track way to
 * express this; WebRTC still falls back to whatever both ends agree on if H.264
 * is unavailable, so nothing breaks where it is not supported.
 */
/* Correct Chromium's native-HLS self-report.
 *
 * `canPlayType("application/vnd.apple.mpegurl")` returns the truthy "maybe" in
 * Chromium/Edge even though desktop Chromium ships no native HLS demuxer. The
 * live room tests that value with a plain truthiness check
 * (`!!canPlayType(...)`, live_room_native.rs), concludes native HLS works, and
 * assigns the playlist straight to `video.src` — which fails with
 * DEMUXER_ERROR_COULD_NOT_PARSE and never loads the hls.js that ships with the
 * app. Reporting "" (the honest answer for this engine) routes playback through
 * hls.js instead.
 *
 * Safari answers "probably" and genuinely has native HLS, so it is untouched;
 * so is any engine where Media Source Extensions cannot run hls.js anyway.
 */
(function () {
  "use strict";
  try {
    var proto = window.HTMLMediaElement && HTMLMediaElement.prototype;
    var canMSE = window.MediaSource &&
      MediaSource.isTypeSupported('video/mp4; codecs="avc1.42E01E"');
    if (proto && canMSE && !proto.__aulaCanPlayTypePatched) {
      var orig = proto.canPlayType;
      proto.canPlayType = function (type) {
        var answer = orig.call(this, type);
        if (typeof type === "string" &&
            /application\/(vnd\.apple\.mpegurl|x-mpegurl)/i.test(type) &&
            answer !== "probably") {
          return "";
        }
        return answer;
      };
      proto.__aulaCanPlayTypePatched = true;
    }
  } catch (e) { /* detection stays as-is if anything here fails */ }

  var PC = window.RTCPeerConnection;
  if (!PC || !window.RTCRtpSender || !RTCRtpSender.getCapabilities) return;
  if (window.__aulaH264Pref) return;
  window.__aulaH264Pref = true;

  function preferH264(transceiver, kindHint) {
    try {
      if (!transceiver || typeof transceiver.setCodecPreferences !== "function") return;
      var kind =
        kindHint ||
        (transceiver.sender && transceiver.sender.track && transceiver.sender.track.kind) ||
        (transceiver.receiver && transceiver.receiver.track && transceiver.receiver.track.kind);
      if (kind !== "video") return;
      var caps = RTCRtpSender.getCapabilities("video");
      if (!caps || !caps.codecs) return;
      var h264 = caps.codecs.filter(function (c) { return /\/h264$/i.test(c.mimeType); });
      if (!h264.length) return;
      var rest = caps.codecs.filter(function (c) { return !/\/h264$/i.test(c.mimeType); });
      transceiver.setCodecPreferences(h264.concat(rest));
    } catch (e) { /* preference is best-effort; never break the call */ }
  }

  // A simulcast publish gives MediaMTX several video tracks on one path. Its
  // HLS muxer writes them into a single rendition, and the resulting fMP4 fails
  // to parse in the browser (DEMUXER_ERROR_COULD_NOT_PARSE after a handful of
  // frames). WebRTC-to-WebRTC tolerates it, HLS does not — so publish one
  // encoding only.
  //
  // That one layer goes out at full resolution, so it takes the limits of the
  // ladder's FULL-resolution layer. The ladder is ordered low -> high, and
  // carrying over its first entry capped the teacher's camera at the
  // thumbnail layer's 150 kbps: a real webcam met that only by dropping to
  // 320x240 at under 10 frames a second, which is what students saw.
  //
  // It is also the one layer EVERY viewer gets, including HLS viewers behind
  // the tunnel, so it is held to what HLS can fetch in real time. Measured
  // through the tunnel, a 1s segment took 1.2-1.5s to fetch at 1.5 Mbps (the
  // player falls behind for good) and ~0.85s at 700 kbps-1 Mbps, where the
  // per-request latency dominates. 800 kbps keeps a 640x480 camera at a full
  // 30 frames a second with that margin.
  var SINGLE_LAYER_MAX_BITRATE = 800000;

  function singleEncoding(init, kind) {
    if (kind !== "video" || !init || !Array.isArray(init.sendEncodings)) return init;
    if (init.sendEncodings.length <= 1) return init;
    var full = null;
    init.sendEncodings.forEach(function (enc) {
      if (!enc) return;
      var scale = enc.scaleResolutionDownBy || 1;
      var fullScale = full ? full.scaleResolutionDownBy || 1 : Infinity;
      if (scale < fullScale ||
          (scale === fullScale && (enc.maxBitrate || 0) > (full.maxBitrate || 0))) {
        full = enc;
      }
    });
    full = full || {};
    var only = {};
    // Carry across only the knobs that are meaningful for a single layer.
    only.maxBitrate = Math.min(full.maxBitrate || SINGLE_LAYER_MAX_BITRATE, SINGLE_LAYER_MAX_BITRATE);
    if (full.maxFramerate != null) only.maxFramerate = full.maxFramerate;
    if (full.active != null) only.active = full.active;
    init.sendEncodings = [only];
    return init;
  }

  var origAddTransceiver = PC.prototype.addTransceiver;
  if (origAddTransceiver) {
    PC.prototype.addTransceiver = function (trackOrKind, init) {
      var kind = typeof trackOrKind === "string"
        ? trackOrKind
        : (trackOrKind && trackOrKind.kind);
      try { singleEncoding(init, kind); } catch (e) { /* ignore */ }
      var t = origAddTransceiver.apply(this, arguments);
      preferH264(t, kind);
      return t;
    };
  }

  // Keep the published resolution constant.
  //
  // WebRTC's default degradation preference lets the encoder drop resolution
  // under load, so a publish ramps 160x120 -> 320x240 -> 480x360 -> 640x480.
  // Each change invalidates the HLS init segment MediaMTX already wrote: the
  // fMP4 that follows no longer matches the declared RESOLUTION/codec string
  // and the browser aborts the stream with DEMUXER_ERROR_COULD_NOT_PARSE after
  // a few frames. Asking the encoder to trade frame rate for resolution keeps
  // one init segment valid for the whole class.
  // ...but that policy is only right for SCREEN content.
  //
  // Applied to a camera it is actively harmful. Under CPU pressure the encoder
  // has exactly two levers, resolution and frame rate; pinning resolution and
  // setting scaleResolutionDownBy=1 removes the first, so the only way it can
  // shed load is to stop emitting frames. Measured on a live class that is not
  // a theoretical concern: the teacher's camera held a steady 640x480 while
  // frame rate collapsed between 1 and 23 fps with up to 6.9 seconds of freeze
  // in a 10-second window — zero packets lost, nothing wrong with the network,
  // the frames were simply never produced.
  //
  // A talking head needs smooth motion far more than it needs a locked 640x480,
  // so camera senders now use "balanced" and are allowed to scale. Screen
  // senders keep the original policy: slides and code must stay legible, screen
  // content is low-motion so losing frame rate costs little, and it is the
  // screen path where a mid-stream resolution change would invalidate the HLS
  // init segment.
  //
  // Screen tracks are identified by the contentHint the capture sets ("text").
  function lockResolution(pc) {
    try {
      pc.getSenders().forEach(function (sender) {
        if (!sender || !sender.track || sender.track.kind !== "video") return;
        var params = sender.getParameters();
        if (!params) return;
        var isScreen = sender.track.contentHint === "text" ||
                       sender.track.contentHint === "detail";
        if (isScreen) {
          params.degradationPreference = "maintain-resolution";
          if (params.encodings && params.encodings.length) {
            params.encodings.forEach(function (enc) { enc.scaleResolutionDownBy = 1; });
          }
        } else {
          params.degradationPreference = "balanced";
          if (params.encodings && params.encodings.length) {
            params.encodings.forEach(function (enc) { delete enc.scaleResolutionDownBy; });
          }
        }
        sender.setParameters(params).catch(function () { /* best effort */ });
      });
    } catch (e) { /* never break the call */ }
  }

  var origSetLocal = PC.prototype.setLocalDescription;
  if (origSetLocal) {
    PC.prototype.setLocalDescription = function () {
      var pc = this;
      return origSetLocal.apply(this, arguments).then(function (r) {
        lockResolution(pc);
        return r;
      });
    };
  }

  var origAddTrack = PC.prototype.addTrack;
  if (origAddTrack) {
    PC.prototype.addTrack = function (track) {
      var sender = origAddTrack.apply(this, arguments);
      try {
        if (track && track.kind === "video") {
          var tx = this.getTransceivers().filter(function (x) { return x.sender === sender; })[0];
          preferH264(tx, "video");
        }
      } catch (e) { /* ignore */ }
      return sender;
    };
  }
})();
