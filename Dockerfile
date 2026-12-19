# syntax=docker/dockerfile:1

# ---------------------------------------------------------------------------
# Build stage - compile the release binary
# ---------------------------------------------------------------------------
FROM rust:1-bookworm AS builder
WORKDIR /app

# Cache dependencies: build once against manifests only, so code changes
# do not invalidate the (slow) dependency compilation layer.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
    && echo "fn main() {}" > src/main.rs \
    && cargo build --release \
    && rm -rf src

# Real build with the actual sources
COPY src ./src
RUN cargo build --release

# ---------------------------------------------------------------------------
# Runtime stage - minimal image with just the binary
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --uid 1001 bot

USER bot
WORKDIR /app

COPY --from=builder /app/target/release/mqttdiscordbot /usr/local/bin/mqttdiscordbot

# Runtime configuration (bot token, broker address, channel IDs) is injected
# via docker-compose `environment:` values - nothing secret is baked in.
ENV RUST_LOG=info
ENTRYPOINT ["mqttdiscordbot"]