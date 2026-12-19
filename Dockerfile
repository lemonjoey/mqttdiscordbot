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

# Real build with the actual sources.
# `touch` is essential: COPY preserves the host file mtimes (older than the
# stub build above), so without it cargo's fingerprint check considers the
# stub artifact fresh and silently keeps shipping `fn main() {}`.
COPY src ./src
RUN touch src/main.rs \
    && cargo build --release

# Sanity guard:
# (a) the real bot binary is ~10 MB; a leftover stub from the dependency-cache
#     stage would be ~300 KB.
# (b) the binary is a working bot, not a crashed artefact: run it exactly as
#     CI/runtimes without config would. It must fail fast with the clear
#     "DISCORD_BOT_SECRET is not set" error (see Config::required) instead of
#     exiting silently or flooding logs. The output is captured to a file and
#     grepped from it - no shell pipes - so hadolint's DL4006 pipefail rule
#     never applies and the guard stays a single predictable `sh -c`.
RUN test "$(stat -c%s target/release/mqttdiscordbot)" -gt 1000000 \
    && (./target/release/mqttdiscordbot >/tmp/config-check.log 2>&1 || true) \
    && grep -q "DISCORD_BOT_SECRET" /tmp/config-check.log

# ---------------------------------------------------------------------------
# Runtime stage - minimal image with just the binary
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim

# Dedicated non-root account. The UID is referenced numerically below
# (`USER 1001`) so the container never relies on name resolution being
# present on the host system (hadolint DL3066).
RUN useradd --system --create-home --uid 1001 bot

# TLS trust anchors, copied straight from the builder image (same Debian
# base, so the CA store is identical). Copying avoids `apt-get` in the
# runtime stage entirely: no package versions to pin (DL3008), no apt
# metadata to clean up, and a smaller layer surface with nothing unnamed
# installed post-build.
COPY --from=builder /usr/share/ca-certificates /usr/share/ca-certificates
COPY --from=builder /etc/ssl/certs /etc/ssl/certs

WORKDIR /app
USER 1001

COPY --from=builder /app/target/release/mqttdiscordbot /usr/local/bin/mqttdiscordbot

# Runtime configuration (bot token, broker address, channel IDs) is injected
# via docker-compose `environment:` values - nothing secret is baked in.
#
# NOTE: deliberately no `ENV RUST_LOG=...` here. A bare `RUST_LOG=info` would
# override the careful default filter compiled into main.rs ("mqttdiscordbot
# =info, serenity=warn, ...") and flood the container logs with serenity's
# internal INFO chatter. Leave RUST_LOG unset; operators can opt in with
# `docker compose up` + `RUST_LOG=...` when they need deeper tracing.
ENTRYPOINT ["mqttdiscordbot"]