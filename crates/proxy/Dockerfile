# syntax=docker/dockerfile:1

# ---- builder ------------------------------------------------------
# Build the proxy in release mode. BuildKit cache mounts keep the cargo
# registry and target dir across rebuilds so source-only changes don't
# recompile the world.
FROM rust:1-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release -p proxy \
    && cp /app/target/release/cli-router-proxy /usr/local/bin/cli-router-proxy

# ---- runner -------------------------------------------------------
FROM debian:bookworm-slim AS runner

# ca-certificates: TLS to upstream LLM providers.
# tzdata: `'localtime'` SQLite modifiers need the host timezone.
# curl: the healthcheck.
# sqlite3: in-container DB helpers (dev:init / dev:reset / seed-requests).
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates tzdata curl sqlite3 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/cli-router-proxy /usr/local/bin/cli-router-proxy

CMD ["cli-router-proxy"]
