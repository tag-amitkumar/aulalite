# syntax=docker/dockerfile:1.7

FROM rust:1.94-slim-bookworm AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev ca-certificates git \
    && rm -rf /var/lib/apt/lists/*

# The design-system crate pulls dioxus-kinetics from a private GitHub repo, so
# cargo must authenticate. Use the git CLI (not libgit2) so credentials flow
# through git config.
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true

# Copy the workspace inputs needed to compile the backend, including embedded
# sqlx migrations.
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY tools/ tools/
COPY migrations/ migrations/

# gh_token is a BuildKit secret (mounted, never written to an image layer). We
# rewrite https://github.com/ to embed it for the fetch, then delete the
# gitconfig before the RUN layer is committed so the token never persists.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=aulalite-backend-target-bookworm,target=/app/target \
    --mount=type=secret,id=gh_token \
    if [ -s /run/secrets/gh_token ]; then \
      git config --global url."https://x-access-token:$(cat /run/secrets/gh_token)@github.com/".insteadOf "https://github.com/"; \
    fi && \
    cargo build --release -p backend && \
    cp /app/target/release/backend /usr/local/bin/backend && \
    rm -f /root/.gitconfig

FROM debian:bookworm-slim

# curl is used by the compose healthcheck (`/healthz`); ffmpeg by the recording
# remux pipeline; ca-certificates for outbound TLS (Firebase JWKS, Stripe, etc.).
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates ffmpeg curl \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/backend /usr/local/bin/backend
EXPOSE 8080
ENV RUST_LOG=info
CMD ["/usr/local/bin/backend"]
