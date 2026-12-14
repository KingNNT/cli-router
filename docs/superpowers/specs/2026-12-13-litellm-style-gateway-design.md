# LiteLLM-style gateway (personal use) — design

> **Partly superseded by
> [2026-12-13-model-list-split-design.md](2026-12-13-model-list-split-design.md).**
> The `models: Vec<ModelAlias>` aliases, `routing[]` rules, `/admin/routing`,
> `ModelAlias`/`ModelTarget { provider, model }` and the Routing web screen
> described below no longer exist: config is now `credentials[]` + `models[]`
> (`ModelEntry` with `ModelTarget { credential, model, thinking_level,
> thinking_force, format }`). Retries/timeout moved to `PUT /admin/settings`
> (`router`) and the web Settings page. `/v1/models`, `/v1/responses`, metrics
> and attribution are unchanged. Read the sections below as history.

## Intent

Grow the proxy toward what LiteLLM Proxy offers, for **one person using many
tools** (Claude Code, Codex CLI, OpenCode, SDK scripts). The user picked the
"personal use" track: virtual keys, budgets and multi-tenant features are out.

Priority order (agreed in conversation):

1. `GET /v1/models`
2. Model aliases ("virtual models") — LiteLLM's `model_list` / model groups
3. `POST /v1/responses` (OpenAI Responses API)
4. Retries, request timeout, Prometheus metrics

Plus one fix the features need: the request log records the *real* leaf
provider and upstream model (today every row says `provider = 'router'`, so
per-provider cost/usage queries are empty).

## Goals

- A client asks for `smart`; the proxy serves it from an ordered list of
  `(provider, upstream model)` targets with failover or round-robin.
- Clients that list models (`/v1/models`) see the aliases and literal routing
  models, in OpenAI shape, or Anthropic shape when `anthropic-version` is sent.
- Clients speaking the Responses API work against any provider (translated
  through Chat Completions).
- Transient upstream failures are retried; hung upstreams time out and fail
  over; `/metrics` exposes request/token/cost/latency counters to Prometheus.

## Non-goals

- Virtual keys, budgets, per-key limits, admin auth beyond the loopback guard.
- `/v1/embeddings`, images, audio, rerank, caching, guardrails, Postgres.
- `GET /v1/models/{id}`, `previous_response_id` / stored responses.
- proxy-tui editors for aliases or router settings (web UI only; the TUI must
  merely round-trip the new config fields).

## Anti-goals

- Breaking existing clients: a config with no aliases and default router
  settings behaves exactly as today.
- New third-party crates (repo policy: prefer a few lines of Rust).

## Approaches considered

**Aliases**

- A. *Alias table resolved inside `RoutingProvider`* (chosen): aliases are a
  new config section; the builder turns each into a pool whose entries carry
  an upstream-model override. Exact alias match wins, then `provider/model`
  namespace, then glob rules. Reuses failover, round-robin, cooldown,
  affinity, quota and concurrency as-is.
- B. Extend glob rules with a per-target model rewrite. Smaller schema change,
  but a "rule" stops meaning "which provider" and the UI gets confusing.
- C. Resolve aliases in `HandleMessages` before routing. Loses failover across
  targets — rejected.

**Responses API**

- A. *Translate Responses ⇄ Chat Completions at the edge* (chosen): the
  handler converts the request to Chat Completions, runs the normal OpenAI
  path (routing, translation to Anthropic, logging), and converts the result
  back, including SSE. One new translator, every provider supported.
- B. Native passthrough to Responses-capable leaves. Faster for Codex but a
  second routing path; deferred.

**Metrics**

- A. *`RequestLogPort` decorator* (chosen): wraps the log writer, remembers
  `(model, started_at)` per in-flight id and records counters on
  `complete`/`fail`. `HandleMessages` is untouched.
- B. A new metrics port called from the use case — more wiring, same data.

## Design

### Attribution (provider + upstream model)

- `RoutingProvider` adds two response headers on every response it returns:
  `x-cli-router-provider` (leaf config name) and `x-cli-router-model` (model
  actually sent upstream). Clients see them (LiteLLM does the same with
  `x-litellm-*`).
- Migration V15: `requests.upstream_model TEXT`.
- `RequestUsage` gains `provider: Option<String>` and
  `upstream_model: Option<String>`. `complete`/`fail` write
  `provider = COALESCE(?, provider)` and `upstream_model`.
- `HandleMessages` fills both from the response and prices with
  `upstream_model` when present, else the requested model.
- `RecentRequestItem.upstream_model` is exposed; the web Requests screen shows
  `alias → upstream` when they differ.

### Model aliases

> **Superseded** by the model-list split: aliases and `routing[]` are now one `models[]` list.

- Config: `models: Vec<ModelAlias>`;
  `ModelAlias { name, strategy: RoutingStrategy, targets: Vec<ModelTarget> }`,
  `ModelTarget { provider, model }`.
- Validation: names non-empty, no whitespace, unique; ≥1 target; target model
  non-empty; target provider exists and is not `disabled`. The existing
  "no routing rules configured" error now fires only when routing **and**
  models are both empty.
- Storage: migration V16 table `model_aliases(position, name UNIQUE,
  strategy, targets JSON)`; saved/loaded with the rest of the config.
- Admin API: `ConfigPayload.models` (serde default) and
  `PUT /admin/models` with `ModelsSectionPayload { models }`. Deleting a
  provider referenced by an alias is rejected.
- Routing: monitor-parked targets are dropped (like routing rules); an alias
  with no routable target is skipped with a warning. The body's `model` is
  rewritten per target. Affinity scores alias entries by `provider/model`;
  quota and concurrency stay keyed by provider.
- Web UI: new **Models** screen (sidebar) to add/edit/remove aliases.

### `GET /v1/models`

- Lists alias names (`owned_by: "cli-router"`), then literal routing patterns
  (no `* ? [ {`; `owned_by` = rule provider), de-duplicated, config order.
- OpenAI shape `{object:"list", data:[{id, object:"model", created:0,
  owned_by}]}`; with an `anthropic-version` header the Anthropic shape
  `{data:[{type:"model", id, display_name, created_at}], has_more:false,
  first_id, last_id}`.
- Data plane (no loopback guard), reads the live config.

### `POST /v1/responses`

- Request → Chat Completions: `instructions` → system; `input` string or
  items (`message` with `input_text`/`output_text`/`input_image` parts,
  `function_call`, `function_call_output`; `reasoning` items skipped;
  `developer` role → `system`); function tools and `tool_choice`;
  `max_output_tokens` → `max_tokens`; `temperature`, `top_p`,
  `parallel_tool_calls`; `reasoning.effort` → `reasoning_effort`;
  `text.format` json_schema/json_object → `response_format`; `stream`.
- Rejected with 400: non-null `previous_response_id`, non-function tool
  types, unknown input item types.
- Response → Responses object (`id: resp_…`, `object: "response"`, `status`
  `completed` or `incomplete` on `finish_reason: length`, `output` message
  and `function_call` items, `usage` with `input_tokens`, `output_tokens`,
  `total_tokens`, cached/reasoning details).
- Streaming: chat SSE chunks → `response.created`, `response.in_progress`,
  `response.output_item.added`, `response.content_part.added`,
  `response.output_text.delta`, `response.function_call_arguments.delta`,
  the matching `.done` events, then `response.completed` (or
  `response.incomplete`), each with `event:` line and `sequence_number`.
- Usage is captured on the chat stream before translation, so logging and
  cost work unchanged. Non-2xx upstream errors pass through as-is.

### Retries and timeout

> **Superseded** (location only): `router` is edited via `PUT /admin/settings`, not `/admin/routing`.

- Settings (stored in `settings`, applied live on save):
  `num_retries` (0–5, default 0) and `request_timeout_secs`
  (1–3600 or unset, default unset).
- Timeout wraps each leaf call; on expiry the attempt fails like a transport
  error (failover moves on, round-robin cools the entry) and, if final, the
  client gets **504** `{"error":{"type":"timeout_error",…}}`.
- Retry wraps the whole routing decision. Retryable: transport errors,
  timeouts, and buffered statuses 429, 500, 502, 503, 504, 529. Not retried:
  proxy quota/all-cooling 429s and streaming responses. Delay
  `min(500ms·2^n, 8s)`; an upstream `retry-after` ≤ 8s raises the delay to
  it; `retry-after` > 8s stops retrying and returns the response.
- `ConfigPayload.router { num_retries, request_timeout_secs }`;
  `RoutingSectionPayload.router` optional (absent keeps current), edited on
  the web Routing screen. (Not Settings: that screen is locked when the
  proxy runs in Docker.) The timeout bounds the call until response headers;
  an open stream keeps the 180s idle timeout.

### Metrics

- `GET /metrics` (Prometheus text, behind the loopback host guard):
  `cli_router_requests_total{provider,model,status}`,
  `cli_router_tokens_total{provider,model,type}` (input, output, cache_read,
  cache_creation), `cli_router_cost_usd_total{provider,model}`,
  `cli_router_request_duration_seconds{provider}` histogram (buckets 0.5, 1,
  2, 5, 10, 30, 60, 120, 300, 600), `cli_router_requests_in_flight`.
- `model` label = upstream model, else requested model; unknown provider →
  `unknown`. In-flight entries older than the sweeper cutoff are dropped.

## Left to the builder

File layout inside the rings, helper names, UI layout details, test fixtures.
