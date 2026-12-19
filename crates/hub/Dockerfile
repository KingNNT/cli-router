# syntax=docker/dockerfile:1

# ---- dev ----------------------------------------------------------
# cargo-watch rebuilds the proxy on change; sqlite3 is for in-container DB
# helpers. The override bind-mounts the checkout over /app and keeps the cargo
# registry and target/ in named volumes, so the host's macOS target/ is never
# used.
FROM rust:1-bookworm AS dev
WORKDIR /app

# rust-toolchain.toml pins channel "stable"; install it under that name so the
# bind-mounted checkout doesn't trigger a rustup auto-install at runtime.
RUN rustup toolchain install stable --profile minimal --component rustfmt,clippy

RUN apt-get update \
    && apt-get install -y --no-install-recommends sqlite3 \
    && rm -rf /var/lib/apt/lists/*

RUN cargo install cargo-watch --locked

# The named volumes mount over these paths and the container runs as
# ${HOST_UID}:${HOST_GID}, so they must be writable by any UID. Recursive: the
# cargo-install step above already populated the registry as root.
RUN mkdir -p /usr/local/cargo/registry /cargo-target \
    && chmod -R 777 /usr/local/cargo/registry /cargo-target

ENV CARGO_TARGET_DIR=/cargo-target

# -w limits watching to Rust sources; without it cargo-watch scans the whole
# bind-mounted checkout (host target/, .worktrees/) and is very slow on macOS.
CMD exec cargo watch -w crates -w Cargo.toml -w Cargo.lock -x "run -p proxy -- --db $DB"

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
