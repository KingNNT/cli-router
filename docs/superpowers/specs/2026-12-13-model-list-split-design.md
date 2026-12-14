# Split providers into credentials and models (LiteLLM-style) — design

## Intent

Today one `providers[]` object mixes **who you are** (auth, URL) with **how a
model behaves** (thinking level, wire format), and three places decide where a
model goes: `routing[]` (glob → provider), `models[]` (alias → targets, added
by the gateway work) and the `provider/model` namespace. Several accounts of
one kind need one provider each, so routing has to name every account.

Split config into two tiers, like LiteLLM's `model_list`:

- **credentials** — one account/key: kind, auth, URL, participation mode,
  concurrency cap, quirks that belong to the upstream kind.
- **models** — the one place that says "a client asking for X is served by
  these `(credential, upstream model)` targets", with per-target thinking and
  wire format.

The user chose a real schema change with **no backwards compatibility**.

## Goals

- `credentials[]` and `models[]` are the only config lists for upstream
  selection. `providers[]`, `routing[]` and `ModelAlias` disappear.
- One resolution order: exact model name → `credential/model` namespace →
  wildcard model name (list order).
- Per-model settings (`thinking_level`, `thinking_force`, wire `format`) live
  on a model **target**, not on the credential.
- Production data survives: a one-way migration turns the old tables into the
  new ones, so OAuth tokens and keys need no re-login.
- Web UI: **Credentials** page and **Models** page; retries/timeout move to
  Settings.

## Non-goals

- Back-compat for old admin API paths, old `ConfigPayload` shape, or old
  proxy-tui binaries. A stale TUI may fail to talk to the new proxy; reinstall.
- Renaming the `provider` column of `requests` or the `provider` field in
  usage/account DTOs: they record the *leaf credential name* and stay so
  history and the Usage screen keep working.
- Virtual keys, budgets, per-model rate limits.
- A models editor in proxy-tui (see Design → TUI).

## Anti-goals

- Losing a stored OAuth token or key during migration.
- Two ways to express the same routing (a "legacy" rule list kept alongside).

## Approaches considered

- **A. Two tiers, routing folded into models** (chosen). One list answers
  "where does model X go". Closest to LiteLLM, least to reason about.
- B. Split credentials but keep `routing[]` and `models[]` separate. Smaller
  diff, but two route tables remain and thinking/format still have no natural
  home.
- C. As A, but thinking/format as credential defaults overridden per target.
  Fewer repeated values, but it puts model behaviour back on the credential,
  which is what the split removes.

## Design

### Config types

```rust
pub struct Config {
    port, proxy_db, pricing_db,
    credentials: Vec<CredentialConfig>,
    models: Vec<ModelEntry>,
    affinity: AffinityConfig,
    quota: Vec<QuotaRule>,        // `provider` field now names a credential
    router: RouterSettings,
}

pub struct CredentialConfig {      // was ProviderConfig, minus per-model fields
    name, mode, kind, auth,
    anthropic_base_url, openai_base_url,
    max_concurrent,
    thinking_mode,                 // MiniMax quirk: a kind-level wire quirk
    sanitize_empty_tools,          // Kimi quirk: a kind-level wire quirk
    format_mode,                   // which of the credential's endpoints may be used
}

pub struct ModelEntry {            // was ModelAlias + RoutingRule
    name: String,                  // exact name or glob, e.g. "smart", "minimax-*"
    strategy: RoutingStrategy,     // failover | round_robin
    targets: Vec<ModelTarget>,     // ordered
}

pub struct ModelTarget {
    credential: String,
    model: String,                 // upstream model; "*" = pass the requested name through
    thinking_level: ThinkingLevel, // default Unset
    thinking_force: bool,
    format: Option<WireFormat>,    // None = decided by the credential's URLs as today
}
```

Removed: `ProviderConfig`, `RoutingRule`, `MatchSpec`, `ModelAlias`,
`model_formats` string and its parser/`ModelFormatTable` glob table.
`thinking_mode` and `sanitize_empty_tools` stay on the credential because they
are properties of the upstream's wire behaviour, not of a chosen model. (Design
call — they were the borderline fields.)

### Resolution order (`RoutingProvider`)

1. Exact `models[].name` match.
2. `credential/model` namespace: target = that credential, upstream model = the
   rest, default thinking, default format. A credential in `monitor`/`disabled`
   mode does not resolve.
3. Wildcard `models[].name` (names containing `*`/`?`/`[`), first match in list
   order. A model named `*` is the catch-all.

Namespace inheritance (amendment): a namespace target does not use bare
defaults when the model list already says how that credential serves that
upstream model. It inherits `thinking_level`, `thinking_force` and `format`
from the first `models[]` entry (list order, exact or wildcard) whose name
matches the upstream model and which has a target on the same credential. This
keeps `opencode_go/minimax-m2` on the Anthropic wire after migration, where the
old `model_formats` applied regardless of how the model was reached. With no
such entry the defaults apply.

An exact name containing `/` still wins over namespace resolution (as aliases
do today). Wildcard names with `model: "*"` targets pass the client's model
name through unchanged — this is how the old `minimax-*` → provider rule is
written.

### Per-target behaviour

- **thinking**: the leaf is built per credential, but the thinking patch is now
  chosen per target. The patch is applied by the pool entry when it forwards
  (the entry already overrides the upstream model per target), keyed by the
  credential's `kind`. Levels outside the kind's list are rejected by
  validation, as today.
- **format**: replaces `model_formats`. A target's `format` forces
  `anthropic` | `openai` | `responses` for that model; `None` keeps
  today's behaviour from the credential's URLs and `format_mode`.
- **concurrency** stays per credential (one semaphore shared by every target
  using it).

### Validation

Model names non-empty, no whitespace, unique, valid glob if wildcard. Every
target names an existing credential in `enabled` or `monitor` mode (monitor
targets are skipped at build time, as parked providers are today; a model with
no live target is skipped with a warning and falls through). `disabled`
credentials are rejected. `thinking_level` must be in the credential kind's
list. At least one credential is required. A credential cannot be deleted
while a model target or quota rule names it (clear error listing them).

### Storage and migration

New tables `credentials` and `models` (V17). The migration, in one
transaction, copies:

- `providers` → `credentials`, same row ids/names, dropping per-model columns.
  Old `reasoning_effort`/thinking columns on a provider become the
  `thinking_level`/`thinking_force` of the targets generated below.
- `routing_rules` + `model_aliases` → `models`:
  - each routing rule `{match, provider, fallback[], strategy}` → a model named
    by its glob with targets `[provider, ...fallback]`, `model: "*"`, carrying
    that provider's old `thinking_level/force`;
  - each alias → a model with its targets (thinking from the provider);
  - provider `model_formats` globs `glob=format` → for each, a model named
    `glob` targeting that provider with `format` set, ordered **before** the
    plain rule for the same provider so it still wins;
  - rule order (by `priority`, then id) is preserved as list position; aliases
    keep their exact-name precedence by construction.
- `quota_rules.provider` already holds a name; unchanged.

After copying, `providers`, `routing_rules`, `model_aliases` are dropped.
`requests` is untouched. Migration has a test over a fixture DB shaped like the
current prod config (OAuth anthropic ×3 in disabled/monitor, bearer kinds, an
`opencode_go` with `model_formats`, one routing rule).

### Admin API (breaking)

- `GET/PUT /admin/config` — `ConfigPayload { credentials, models, quota,
  affinity, router, port, ... }`.
- `POST /admin/credentials`, `PUT|DELETE /admin/credentials/{name}`,
  `POST /admin/credentials/{name}/test` (replace the `/admin/providers*` paths).
- `PUT /admin/models` replaces the whole model list (as today).
  `PUT /admin/routing` is removed; `PUT /admin/settings` keeps affinity and
  gains `router` (retries/timeout) if not already there.
- `GET /admin/credential-kinds` replaces `/admin/provider-kinds`; the
  `model_formats` prefill field becomes `suggested_models` — an optional list of
  `{name, format}` seeds (the OpenCode Go table) the UI offers when creating a
  model for that kind.
- OAuth endpoints: `provider_name` → `credential_name` in the three
  start/complete request bodies.
- Usage/account/status DTOs keep `provider` (the leaf credential name).
- `/v1/models` lists model names (exact names; wildcard entries are listed by
  their pattern, as today for glob rules).

### Web UI

- **Providers → Credentials** (`/credentials`): kind, auth, URLs, mode,
  concurrency, kind quirks, sign-in, test. No thinking/format/model fields.
- **Models** (`/models`): merges today's Routing rules and Models aliases into
  one editable list. Each row: name (exact or wildcard), strategy, ordered
  targets, each with credential select, upstream model, thinking level (only
  the levels the kind offers), thinking force, format. "Add from template" uses
  `suggested_models`.
- **Routing** page removed. **Settings** gains Affinity and Retries/Timeout.
- **Quota** unchanged apart from labelling credentials.
- OpenAPI snapshot regenerated; types regenerated.

### TUI

proxy-tui keeps working for credentials: list, add/edit/delete, OAuth and Muse
login, test, usage and account views. The routing screen becomes **read-only**
model list. It must round-trip `models` unchanged on every `put_config` (as it
round-trips aliases today).

### Docs

Update `docs/specs/provider-config.md` and CLAUDE.md for the new shape.

## Constraints

- No new third-party crates.
- Clean-architecture rings as in CLAUDE.md; config types stay in `config.rs`,
  builder logic in `adapters/providers/`.
- Gates: `cargo fmt`, `cargo clippy --workspace -- -D warnings`,
  `cargo test --workspace`, and in `apps/web`: typecheck, lint, test,
  `check:api`, build.
- Migration must be idempotent under the existing `user_version` loop and is
  one-way (no down migration).

## Left to the builder

Exact column layout of the new tables, internal refactor of `PoolEntry` to
carry the per-target thinking patch, UI layout and wording, test fixtures.

## Staging (for the plan)

1. Config types, validation, DB tables + migration, with tests.
2. Router/builder: resolution order, per-target thinking and format; remove
   `model_formats` machinery.
3. Admin API, DTOs, OpenAPI, use cases, OAuth field rename.
4. proxy-tui adaptation.
5. Web: Credentials and Models pages, Settings, remove Routing.
6. Docs.
