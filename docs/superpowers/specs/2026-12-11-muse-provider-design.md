# Muse Code provider with device login

## Intent

Use a paid Meta **Muse Code** subscription through the proxy. The user signs in
with the same Meta account they use on the web, approves the login in a
browser, and from then on any tool can call `127.0.0.1:8787` as a normal API,
billed to that subscription.

## Goals

- New provider kind `muse` that routes to the Meta Model API.
- Device-code login started from proxy-tui: the TUI shows a link and a code,
  the user approves in the browser, presses Enter, and the provider is ready.
- A key pasted by hand (`META_API_KEY` from the Meta dashboard) also works,
  through the existing `api_key`/`bearer` auth kinds.

## Non-goals

- Subscription usage / quota in the Account tab (`NoopAccountUsage`).
- Reading the Muse Code CLI's Keychain credential.
- Thinking-level presets for Muse models (empty list, like `opencode_go`).

## Upstream facts

From Meta's Model API docs and the `opencodex` source (`src/oauth/meta-muse-device.ts`),
which is a third-party reverse-engineering — **not vendor documentation**:

| Step | Request |
|---|---|
| Device authorization | `POST https://auth.meta.com/oidc/device/authorization/`, form `client_id` → `device_code`, `user_code`, `verification_uri` (fallback `https://auth.meta.com/oauth/device/`), `verification_uri_complete?`, `interval`, `expires_in` |
| Token poll | `POST https://auth.meta.com/oidc/device/token/`, form `client_id`, `device_code`, `grant_type=urn:ietf:params:oauth:grant-type:device_code` → `access_token`, or `error` ∈ `authorization_pending`, `slow_down`, `expired_token`, `access_denied` |
| Key mint | `POST https://api.meta.ai/muse-code/key`, `Authorization: Bearer <access_token>`, JSON `{"onboard":true}` → `api_key` (`LLM\|<digits>\|<token>`), `require_payment`, `action_url` |
| Inference | base `https://api.meta.ai/v1`: `/chat/completions` (OpenAI) and `/messages` (Anthropic), `Authorization: Bearer <api_key>` |

Every auth request sends `Accept: application/json` and `x-api-version: 1.0.0`.
`client_id` is Muse Code's own public client `1031625952748946`. Meta rejects
refresh grants on it; the minted key does not expire, so nothing refreshes.

**Risk:** this reuses Muse Code's client id outside Muse Code. Meta can change
or block it at any time; the provider then still works with a pasted key.

## Approaches

1. **Device login inside the proxy** — chosen. Self-contained, no CLI install,
   the user approves with their web session.
2. Paste a dashboard key only — works already via `bearer`; kept as fallback.
3. Read the Muse Code CLI's Keychain entry (like `codex_auto`) — rejected: needs
   the CLI installed and the source itself calls this unsupported.

## Design

- **Kind:** `ProviderKind::Muse` (`"muse"`), default URLs
  `https://api.meta.ai` (Anthropic) and `https://api.meta.ai/v1` (OpenAI),
  no quirks, no thinking levels, `NoopAccountUsage`.
- **Stored auth:** the minted key as `AuthConfig::Bearer { value }`. No new
  auth variant — it is a plain long-lived bearer key.
- **Adapter** `adapters/oauth/muse.rs`: `start_device`, `poll_token`,
  `mint_key` over a `MuseEndpoints` struct (overridable in tests), and a
  `MuseSessionStore` keyed by a random session id holding the device code and
  its deadline.
- **Admin API:**
  - `POST /admin/oauth/muse/start` (`StartOAuthRequest`) →
    `StartOAuthResponse { authorization_url, state_id, user_code }`.
    `authorization_url` is `verification_uri_complete` when present.
    `user_code` is a new optional field (`serde(default)`), absent for the
    other flows.
  - `POST /admin/oauth/muse/complete` (`CompleteOAuthRequest`, `code` ignored)
    polls the token endpoint **once**. Pending / slow-down →
    `success: false, pending: true` and the session is kept. Approved → mint
    key, store `Bearer`, save config, hot reload. Denied / expired / mint
    failure / `require_payment` → error and the session is dropped.
    `pending` is a new optional field on `CompleteOAuthResponse`.
- **TUI:** new auth kind `login (muse)`. The awaiting screen shows the URL and
  the code; Enter needs no pasted code. A pending answer keeps the screen open
  with a "not approved yet" note instead of failing.

## Left to the builder

Exact TUI wording and layout; test fixtures.
