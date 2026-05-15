# syntax=docker/dockerfile:1.7

FROM rust:1.94-slim-bookworm AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# Copy the workspace inputs needed to compile the backend, including embedded
# sqlx migrations.
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY tools/ tools/
COPY migrations/ migrations/

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=aulalite-backend-target-bookworm,target=/app/target \
    cargo build --release -p backend && \
    cp /app/target/release/backend /usr/local/bin/backend

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/backend /usr/local/bin/backend
EXPOSE 8080
ENV RUST_LOG=info
CMD ["/usr/local/bin/backend"]
