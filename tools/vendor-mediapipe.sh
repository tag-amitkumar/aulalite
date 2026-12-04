#!/usr/bin/env bash
# Vendor MediaPipe Tasks-Vision (ImageSegmenter / selfie segmentation) into the
# shell-web public assets so background blur / virtual backgrounds work fully
# OFFLINE — no CDN dependency at class time. Re-run to update the pinned version.
#
# Usage:  bash tools/vendor-mediapipe.sh                   # fetch + verify
#         bash tools/vendor-mediapipe.sh --write-manifest  # fetch + re-pin hashes
# Output: crates/shell-web/public/vendor/mediapipe/{vision_bundle.mjs,wasm/*,selfie_segmenter.tflite}
#
# tools/mediapipe.sha256 pins the exact bytes of all six artifacts and MUST be
# regenerated (--write-manifest) in the same commit that bumps VER/MODEL_REV.
#
# The blur bridge (public/assets/blur-bridge.js) imports vision_bundle.mjs and
# points FilesetResolver at ./wasm. If these files are absent the bridge reports
# unsupported and the app falls back to publishing the raw camera (no blur),
# so a missing vendor step degrades gracefully rather than breaking video.
set -euo pipefail

# Validate arguments BEFORE downloading. A typo such as `--write-manifiest`
# must not fall through to verify mode and silently leave the manifest stale.
MODE="${1:-verify}"
if [ "$#" -gt 1 ] || { [ "$MODE" != "verify" ] && [ "$MODE" != "--write-manifest" ]; }; then
  echo "usage: bash tools/vendor-mediapipe.sh [--write-manifest]" >&2
  exit 2
fi

# Both the npm package and the model revision are pinned. Never use the model
# bucket's `/latest/` alias here: it silently re-points, so two runs of this
# script could vendor different weights under the same commit message.
VER="0.10.18"
MODEL_REV="1"
CDN="https://cdn.jsdelivr.net/npm/@mediapipe/tasks-vision@${VER}"
MODEL="https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter/float16/${MODEL_REV}/selfie_segmenter.tflite"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/crates/shell-web/public/vendor/mediapipe"
mkdir -p "$DEST/wasm"

fetch() { # url dest
  echo "  fetch $(basename "$2")"
  curl -fsSL -o "$2" "$1"
}

echo "Vendoring @mediapipe/tasks-vision@${VER} -> $DEST"
fetch "$CDN/vision_bundle.mjs"                      "$DEST/vision_bundle.mjs"
fetch "$CDN/wasm/vision_wasm_internal.js"           "$DEST/wasm/vision_wasm_internal.js"
fetch "$CDN/wasm/vision_wasm_internal.wasm"         "$DEST/wasm/vision_wasm_internal.wasm"
fetch "$CDN/wasm/vision_wasm_nosimd_internal.js"    "$DEST/wasm/vision_wasm_nosimd_internal.js"
fetch "$CDN/wasm/vision_wasm_nosimd_internal.wasm"  "$DEST/wasm/vision_wasm_nosimd_internal.wasm"
fetch "$MODEL"                                      "$DEST/selfie_segmenter.tflite"

# Integrity gate. MANIFEST is committed alongside the binaries, so a changed
# upstream byte aborts the vendor step instead of landing as an opaque binary
# diff. Regenerate it DELIBERATELY in the same commit that bumps VER or
# MODEL_REV:  bash tools/vendor-mediapipe.sh --write-manifest
MANIFEST="$ROOT/tools/mediapipe.sha256"

if command -v sha256sum >/dev/null 2>&1; then
  SHA_SUM=(sha256sum)
  SHA_CHECK=(sha256sum --check --strict)
else
  SHA_SUM=(shasum -a 256)
  SHA_CHECK=(shasum -a 256 --check --strict)
fi

if [ "$MODE" = "--write-manifest" ]; then
  # LC_ALL=C sort keeps the manifest byte-stable across platforms.
  ( cd "$DEST" && find . -type f | LC_ALL=C sort | while IFS= read -r f; do
      "${SHA_SUM[@]}" "$f"
    done ) >"$MANIFEST"
  echo "Wrote $MANIFEST — commit it in the same change as the binaries."
elif [ -f "$MANIFEST" ]; then
  echo "Verifying downloads against tools/mediapipe.sha256"
  ( cd "$DEST" && "${SHA_CHECK[@]}" "$MANIFEST" )
else
  echo "WARNING: $MANIFEST is absent, so nothing verified these downloads." >&2
  echo "         Review the resulting binary diff, then run:" >&2
  echo "           bash tools/vendor-mediapipe.sh --write-manifest" >&2
fi

echo "Done. Vendored files:"
( cd "$DEST" && find . -type f -exec ls -l {} \; | awk '{print "  " $5 "\t" $9}' )
