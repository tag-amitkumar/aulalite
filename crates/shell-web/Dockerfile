# syntax=docker/dockerfile:1.7

# Pinned by digest for reproducible builds (trailing tag is informational). The
# builder uses the same -slim-bookworm base as the backend so both Rust compiles
# share one toolchain image and the frontend builder no longer silently tracks a
# newer Debian. Bump deliberately, never silently.
FROM rust:1.94-slim-bookworm@sha256:cf9dd0ec73e75f827fe59123fff9dc65af1a1c8363c3c31ee8d7f8ad0b6a5fb2 AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev ca-certificates binaryen git \
    && rm -rf /var/lib/apt/lists/*

# design-system pulls dioxus-kinetics from a PUBLIC GitHub repo (anonymous fetch,
# no credentials). The git CLI is kept for cargo's fetch.
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true

# Bound peak build memory so a concurrent backend+frontend `docker compose build`
# does not OOM the WSL2/Docker VM and drop BuildKit's gRPC stream. See the matching
# block in crates/backend/Dockerfile for the full explanation. These also apply to
# the `cargo install dioxus-cli` compile below (it inherits the env).
ENV CARGO_BUILD_JOBS=4
ENV CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1

RUN rustup target add wasm32-unknown-unknown

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY tools/ tools/
COPY migrations/ migrations/

# Dioxus optimizes public .js assets with esbuild. The vendored MediaPipe
# Emscripten loaders contain Node fallback branches (`require("fs")` /
# `require("path")`) that are safe in browsers but produce noisy esbuild errors
# before Dioxus falls back to copying. Keep those files out of the optimizer and
# restore them verbatim into the final static bundle.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    mkdir -p /tmp/mediapipe-wasm-js && \
    mv crates/shell-web/public/vendor/mediapipe/wasm/*_internal.js /tmp/mediapipe-wasm-js/ && \
    cargo install dioxus-cli --version 0.7.4 --locked && \
    cd crates/shell-web && dx build --release && \
    mkdir -p /tmp/frontend-dist && \
    cp -r /app/target/dx/shell-web/release/web/public/* /tmp/frontend-dist/ && \
    mkdir -p /tmp/frontend-dist/vendor/mediapipe/wasm && \
    cp /tmp/mediapipe-wasm-js/*_internal.js /tmp/frontend-dist/vendor/mediapipe/wasm/

# Unprivileged nginx (runs as uid 101 `nginx`, never root). Pinned by digest.
FROM nginxinc/nginx-unprivileged:alpine@sha256:85bcbc6b2edd325462560c597d784ecee415024f1c6a004e53ac5f202b8ca561
COPY --from=builder /tmp/frontend-dist/ /usr/share/nginx/html/

# Write the site config as root at build time, then drop back to the image's
# unprivileged `nginx` user for runtime.
USER root
RUN cat <<'EOF' > /etc/nginx/conf.d/default.conf
map $http_upgrade $connection_upgrade {
    default upgrade;
    '' close;
}

server {
    listen 3000;
    root /usr/share/nginx/html;
    index index.html;

    # Security headers for the HTML/asset origin (the backend sets its own headers
    # on /v1 JSON responses; these protect the document origin nginx serves). No
    # Content-Security-Policy is set here on purpose: the SPA relies on inline
    # bootstrap scripts, the gstatic-hosted Firebase SDK, and plain-http MediaMTX
    # endpoints in dev, so a restrictive CSP would break it — CSP belongs to the
    # app where those sources are known.
    add_header X-Content-Type-Options "nosniff" always;
    add_header X-Frame-Options "DENY" always;
    add_header Referrer-Policy "strict-origin-when-cross-origin" always;

    location /v1/ {
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        # Live-room WebSockets can sit idle (no chat/presence traffic) for long
        # stretches; nginx's 60s default proxy timeout would drop them and trigger
        # reconnect storms. Allow long-lived idle upstream sockets.
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_pass http://backend:8080;
    }

    location / {
        try_files $uri $uri/ /index.html;
    }
}
EOF
USER nginx

EXPOSE 3000

# Image-level liveness probe (compose healthcheck overrides where defined). wget
# is the BusyBox built-in present in the alpine image (no curl). Use 127.0.0.1,
# not localhost: nginx binds IPv4 0.0.0.0:3000 only and BusyBox wget would try
# ::1 (IPv6) for localhost and get connection-refused.
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=6 \
    CMD wget -q --spider http://127.0.0.1:3000/ || exit 1
