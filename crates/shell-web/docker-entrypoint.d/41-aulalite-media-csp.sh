#!/bin/sh
set -eu

# The live room fetches WHIP/WHEP (WebRTC signalling) and HLS straight from
# MediaMTX, which is a different origin from the app. The document CSP allows
# `https:` for those, so a production deployment — where MediaMTX is published
# over managed TLS — is already covered and this script adds nothing.
#
# Local Docker publishes MediaMTX over plain HTTP on other ports
# (http://localhost:8889 for WebRTC, http://localhost:8888 for HLS). Those match
# neither 'self' (different port = different origin) nor `https:`, so the browser
# refuses the WHIP/WHEP fetch with "Failed to fetch" and the room shows a stream
# error. Rather than widening the CSP to something like `http:`, emit exactly the
# media origins this container is configured to talk to.
#
# Writes the `$aulalite_media_origins` map consumed by the connect-src/media-src
# directives in conf.d/default.conf.

conf=/etc/nginx/conf.d/00-aulalite-media-origins.conf

# Strip any path/query, keeping scheme://host[:port] — a CSP source expression
# must be an origin, and a trailing path makes the whole directive invalid.
origin_of() {
  printf '%s' "$1" | sed -n 's|^\([A-Za-z][A-Za-z0-9+.-]*://[^/?#]*\).*$|\1|p'
}

origins=""
for raw in "${MEDIAMTX_PUBLIC_WEBRTC_URL:-}" "${MEDIAMTX_PUBLIC_HLS_URL:-}" \
           "${AULALITE_EXTRA_MEDIA_ORIGINS:-}"; do
  [ -n "$raw" ] || continue
  # AULALITE_EXTRA_MEDIA_ORIGINS may carry a comma/space separated list.
  for item in $(printf '%s' "$raw" | tr ',' ' '); do
    origin=$(origin_of "$item")
    [ -n "$origin" ] || continue
    case " $origins " in
      *" $origin "*) ;;                 # already listed
      *) origins="${origins:+$origins }$origin" ;;
    esac
  done
done

# `add_header` interpolates this variable into the CSP, so a stray quote or
# semicolon here would let configuration data terminate the directive early.
case "$origins" in
  *[\"\;]*)
    echo >&2 "AulaLite web startup refused: media origin contains an illegal character: $origins"
    exit 1
    ;;
esac

printf 'map $host $aulalite_media_origins {\n    default "%s";\n}\n' "$origins" > "$conf"

if [ -n "$origins" ]; then
  echo "AulaLite media CSP origins: $origins"
else
  echo "AulaLite media CSP origins: none configured (https: sources only)."
fi
