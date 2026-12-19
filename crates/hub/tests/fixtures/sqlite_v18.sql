-- The final cli-router proxy.db shape (schema version 18), for import tests.
-- Tests set PRAGMA user_version themselves.
CREATE TABLE users (
    id          INTEGER PRIMARY KEY,
    external_id TEXT UNIQUE NOT NULL,
    created_at  INTEGER NOT NULL
);
INSERT INTO users (external_id, created_at) VALUES ('local', 0);

CREATE TABLE api_keys (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id),
    name         TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE TABLE requests (
    id                       TEXT PRIMARY KEY,
    user_id                  INTEGER NOT NULL REFERENCES users(id),
    api_key_id               INTEGER REFERENCES api_keys(id),
    provider                 TEXT NOT NULL,
    model                    TEXT NOT NULL,
    status                   TEXT NOT NULL,
    started_at               INTEGER NOT NULL,
    finished_at              INTEGER,
    error_message            TEXT,
    input_tokens             INTEGER,
    output_tokens            INTEGER,
    cache_read_tokens        INTEGER,
    cache_creation_tokens    INTEGER,
    cost_usd                 REAL,
    translation_direction    TEXT,
    upstream_model           TEXT
);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE quota_rules (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    provider          TEXT NOT NULL,
    window            TEXT NOT NULL,
    max_requests      INTEGER,
    max_input_tokens  INTEGER,
    max_output_tokens INTEGER,
    warn_pct          INTEGER NOT NULL DEFAULT 80
);

CREATE TABLE credentials (
    position             INTEGER NOT NULL,
    name                 TEXT NOT NULL UNIQUE,
    kind                 TEXT NOT NULL,
    mode                 TEXT NOT NULL DEFAULT 'enabled',
    base_url             TEXT,
    openai_base_url      TEXT,
    format_mode          TEXT NOT NULL DEFAULT 'both',
    thinking_mode        TEXT NOT NULL DEFAULT 'split_only',
    max_concurrent       INTEGER,
    sanitize_empty_tools INTEGER NOT NULL DEFAULT 0,
    auth_type            TEXT NOT NULL,
    auth_api_key         TEXT,
    auth_bearer          TEXT,
    auth_access_token    TEXT,
    auth_refresh_token   TEXT,
    auth_expires_at_ms   INTEGER
);

CREATE TABLE models (
    position INTEGER NOT NULL,
    name     TEXT NOT NULL UNIQUE,
    strategy TEXT NOT NULL DEFAULT 'failover',
    targets  TEXT NOT NULL
);

INSERT INTO settings (key, value) VALUES
    ('port', '8787'),
    ('proxy_db', '/old/proxy.db'),
    ('pricing_db', '/old/pricing.db'),
    ('affinity_enabled', 'false'),
    ('affinity_headers', '["x-session-id"]'),
    ('num_retries', '2'),
    ('request_timeout_secs', '90');

INSERT INTO credentials (position, name, kind, auth_type, auth_api_key) VALUES
    (0, 'zai', 'zai', 'api_key', 'sk-zai-secret');
INSERT INTO credentials (position, name, kind, auth_type) VALUES
    (1, 'codex', 'codex', 'codex_auto');
INSERT INTO credentials (position, name, kind, auth_type, auth_access_token, auth_refresh_token, auth_expires_at_ms) VALUES
    (2, 'claude', 'anthropic', 'anthropic_oauth', 'at-1', 'rt-1', 1767225600000);
INSERT INTO credentials (position, name, kind, auth_type) VALUES
    (3, 'legacy', 'openai', 'passthrough');

INSERT INTO models (position, name, strategy, targets) VALUES
    (0, 'glm-4.6', 'failover', '[{"credential":"zai","model":"glm-4.6"}]'),
    (1, 'smart', 'round_robin', '[{"credential":"claude","model":"claude-opus-4"},{"credential":"zai","model":"glm-4.6"}]');

INSERT INTO quota_rules (provider, window, max_requests, warn_pct) VALUES
    ('zai', '5h', 100, 90);

INSERT INTO requests (id, user_id, provider, model, status, started_at, finished_at,
                      input_tokens, output_tokens, cost_usd, upstream_model) VALUES
    ('r1', 1, 'zai', 'glm-4.6', 'completed', 1766000000123, 1766000001000, 10, 20, 0.0125, NULL),
    ('r2', 1, 'claude', 'smart', 'errored', 1766000002000, NULL, NULL, NULL, NULL, 'claude-opus-4'),
    ('r3', 1, 'zai', 'glm-4.6', 'started', 1766000003000, NULL, NULL, NULL, NULL, NULL);
-- An upstream error body with a NUL byte (seen in real data).
UPDATE requests SET error_message = 'upstream' || char(0) || 'garbage' WHERE id = 'r2';
