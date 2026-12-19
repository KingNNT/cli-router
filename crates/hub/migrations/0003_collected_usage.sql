-- Usage rows pushed by local collectors (phase 5). One row per assistant
-- message, identified by (machine_name, source, source_message_id).

CREATE TABLE collected_usage (
    id                  bigserial PRIMARY KEY,
    user_id             bigint REFERENCES users (id) ON DELETE SET NULL,
    machine_name        text NOT NULL,
    source              text NOT NULL CHECK (source IN ('opencode', 'claude_code', 'codex')),
    source_message_id   text NOT NULL,
    session_id          text NOT NULL,
    project             text NOT NULL,
    model               text NOT NULL,
    provider            text NOT NULL,
    occurred_at         timestamptz NOT NULL,
    input_tokens        bigint NOT NULL DEFAULT 0,
    output_tokens       bigint NOT NULL DEFAULT 0,
    reasoning_tokens    bigint NOT NULL DEFAULT 0,
    cache_read_tokens   bigint NOT NULL DEFAULT 0,
    cache_write_tokens  bigint NOT NULL DEFAULT 0,
    source_cost_usd     float8,
    cost_usd            float8,
    received_at         timestamptz NOT NULL DEFAULT now(),
    UNIQUE (machine_name, source, source_message_id)
);
CREATE INDEX collected_usage_occurred_at ON collected_usage (occurred_at);
CREATE INDEX collected_usage_user_id ON collected_usage (user_id);
