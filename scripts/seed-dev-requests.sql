-- Seed mock requests into the dev Postgres database.
--
-- Usage:  mise run dev:seed-requests
--         SEED_COUNT=500 mise run dev:seed-requests
--
-- Inserts randomized rows spanning the last 7 days with realistic
-- provider/model/status distributions.  Safe to run multiple times
-- (rows accumulate; use `mise run dev:reset` to wipe).
--
-- The task passes the row count as the psql variable `count`.

INSERT INTO requests (
    id, provider, model, status,
    started_at, finished_at,
    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
    cost_usd, translation_direction
)
SELECT
    md5(random()::text || clock_timestamp()::text),
    (ARRAY['anthropic', 'zai', 'openai'])[1 + floor(random() * 3)::int],
    (ARRAY['claude-3-5-sonnet-20241022', 'claude-3-5-haiku-20241022', 'glm-4.6',
           'gpt-4o', 'gpt-4o-mini'])[1 + floor(random() * 5)::int],
    -- 80% completed, 20% errored
    CASE WHEN random() < 0.8 THEN 'completed' ELSE 'errored' END,
    s.started_at,
    -- finished 0.5–3 seconds after start
    s.started_at + make_interval(secs => 0.5 + random() * 2.5),
    100 + floor(random() * 100000)::bigint,
    50 + floor(random() * 10000)::bigint,
    floor(random() * 20000)::bigint,
    floor(random() * 5000)::bigint,
    -- cost_usd: $0 – $10
    round((random() * 10)::numeric, 6),
    -- ~1/3 each: passthrough (NULL), A->O, O->A
    (ARRAY[NULL, 'anthropic→openai', 'openai→anthropic'])[1 + floor(random() * 3)::int]
FROM (
    SELECT now() - random() * interval '7 days' AS started_at
    FROM generate_series(1, :count)
) AS s;
