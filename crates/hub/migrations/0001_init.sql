-- llm-hub initial schema. Mirrors the final SQLite shape (schema.rs V18) with
-- Postgres types: timestamptz for times, numeric(18,8) for USD, bytea for
-- encrypted credential secrets, jsonb for model targets.

CREATE TABLE settings (
    key   text PRIMARY KEY,
    value text NOT NULL
);

CREATE TABLE credentials (
    position             integer NOT NULL,
    name                 text    NOT NULL UNIQUE,
    kind                 text    NOT NULL,
    mode                 text    NOT NULL DEFAULT 'enabled',
    base_url             text,
    openai_base_url      text,
    format_mode          text    NOT NULL DEFAULT 'both',
    thinking_mode        text    NOT NULL DEFAULT 'split_only',
    max_concurrent       integer,
    sanitize_empty_tools boolean NOT NULL DEFAULT false,
    auth_type            text    NOT NULL,
    auth_api_key         bytea,
    auth_bearer          bytea,
    auth_access_token    bytea,
    auth_refresh_token   bytea,
    auth_expires_at      timestamptz
);

CREATE TABLE models (
    position integer NOT NULL,
    name     text    NOT NULL UNIQUE,
    strategy text    NOT NULL DEFAULT 'failover',
    targets  jsonb   NOT NULL
);

CREATE TABLE quota_rules (
    id                bigserial PRIMARY KEY,
    provider          text    NOT NULL,
    "window"          text    NOT NULL,
    max_requests      bigint,
    max_input_tokens  bigint,
    max_output_tokens bigint,
    warn_pct          integer NOT NULL DEFAULT 80
);

-- user_id / api_key_id get their foreign keys with the auth tables (phase 3).
CREATE TABLE requests (
    id                    text PRIMARY KEY,
    user_id               bigint,
    api_key_id            bigint,
    provider              text NOT NULL,
    model                 text NOT NULL,
    upstream_model        text,
    status                text NOT NULL,
    started_at            timestamptz NOT NULL,
    finished_at           timestamptz,
    error_message         text,
    input_tokens          bigint,
    output_tokens         bigint,
    cache_read_tokens     bigint,
    cache_creation_tokens bigint,
    cost_usd              numeric(18, 8),
    translation_direction text
);

CREATE INDEX idx_requests_started          ON requests (started_at DESC);
CREATE INDEX idx_requests_provider_started ON requests (provider, started_at);
CREATE INDEX idx_requests_model            ON requests (model);

-- Same columns and two-key lookup invariant as .claude/rules/data-shape.md.
CREATE TABLE pricing (
    lookup_key            text PRIMARY KEY,
    model_id              text NOT NULL,
    provider_id           text NOT NULL,
    input_per_token       double precision NOT NULL,
    output_per_token      double precision NOT NULL,
    cache_read_per_token  double precision,
    cache_write_per_token double precision,
    last_synced_at        date NOT NULL
);

CREATE INDEX idx_pricing_model_id ON pricing (model_id);
