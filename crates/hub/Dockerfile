# syntax=docker/dockerfile:1

# ---- dev ----------------------------------------------------------
# cargo-watch rebuilds the hub on change; sqlite3 reads old SQLite files for
# `llm-hub import-sqlite`. The override bind-mounts the checkout over /app and keeps the cargo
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
CMD exec cargo watch -w crates -w Cargo.toml -w Cargo.lock -x "run -p hub"

# ---- builder ------------------------------------------------------
# Build the hub in release mode. BuildKit cache mounts keep the cargo
# registry and target dir across rebuilds so source-only changes don't
# recompile the world.
FROM rust:1-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
# sqlx query macros build from the committed offline cache: there is no
# database at image build time.
COPY .sqlx/ .sqlx/
ENV SQLX_OFFLINE=true

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release -p hub \
    && cp /app/target/release/llm-hub /usr/local/bin/llm-hub

# ---- runner -------------------------------------------------------
FROM debian:bookworm-slim AS runner

# ca-certificates: TLS to upstream LLM providers.
# tzdata: day buckets use the IANA zone in TZ.
# curl: the healthcheck.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates tzdata curl \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/llm-hub /usr/local/bin/llm-hub

# A fixed non-root user. ~/.codex is where an OpenAI OAuth login's auth.json
# is read from (mounted read-only on the VPS). The local compose stack
# overrides the user with the host's UID.
RUN groupadd --gid 10001 llmhub \
    && useradd --uid 10001 --gid 10001 --home-dir /home/llmhub --create-home llmhub \
    && mkdir /home/llmhub/.codex \
    && chown 10001:10001 /home/llmhub/.codex
ENV HOME=/home/llmhub
WORKDIR /home/llmhub
USER 10001:10001

CMD ["llm-hub"]
