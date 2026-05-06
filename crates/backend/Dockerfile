# syntax=docker/dockerfile:1.7

FROM rust:1.94-slim AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# Copy the current workspace inputs. Later plan tasks add migrations/tools and
# can extend this list when those paths exist.
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release -p backend && \
    cp /app/target/release/backend /usr/local/bin/backend

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/backend /usr/local/bin/backend
EXPOSE 8080
ENV RUST_LOG=info
CMD ["/usr/local/bin/backend"]
