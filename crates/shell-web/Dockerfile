# syntax=docker/dockerfile:1.7

FROM rust:1.94-slim AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev ca-certificates binaryen git \
    && rm -rf /var/lib/apt/lists/*

# design-system pulls dioxus-kinetics from a private GitHub repo; use the git
# CLI so a BuildKit-secret credential can authenticate the fetch.
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true

RUN rustup target add wasm32-unknown-unknown

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY tools/ tools/
COPY migrations/ migrations/

# Fail fast if the gh_token secret is empty: dioxus-kinetics is PRIVATE, so an
# unauthenticated fetch 404s and surfaces as a misleading "revision not found".
# An empty secret usually means GH_TOKEN wasn't set (PowerShell needs
# `$env:GH_TOKEN = (gh auth token)`, not the bash `GH_TOKEN=... cmd` prefix).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    --mount=type=secret,id=gh_token \
    if [ ! -s /run/secrets/gh_token ]; then \
      echo 'ERROR: gh_token build secret is empty — cannot fetch the private dioxus-kinetics dep.' >&2; \
      echo 'Set the token first, then rebuild. PowerShell:' >&2; \
      echo '  $env:GH_TOKEN = (gh auth token); docker compose up -d --build' >&2; \
      echo 'bash:  GH_TOKEN=$(gh auth token) docker compose up -d --build' >&2; \
      exit 1; \
    fi && \
    git config --global url."https://x-access-token:$(cat /run/secrets/gh_token)@github.com/".insteadOf "https://github.com/" && \
    cargo install dioxus-cli --version 0.7.4 --locked && \
    cd crates/shell-web && dx build --release && \
    mkdir -p /tmp/frontend-dist && \
    cp -r /app/target/dx/shell-web/release/web/public/* /tmp/frontend-dist/ && \
    rm -f /root/.gitconfig

FROM nginx:alpine
COPY --from=builder /tmp/frontend-dist/ /usr/share/nginx/html/

RUN cat <<'EOF' > /etc/nginx/conf.d/default.conf
map $http_upgrade $connection_upgrade {
    default upgrade;
    '' close;
}

server {
    listen 3000;
    root /usr/share/nginx/html;
    index index.html;

    location /v1/ {
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_pass http://backend:8080;
    }

    location / {
        try_files $uri $uri/ /index.html;
    }
}
EOF

EXPOSE 3000
