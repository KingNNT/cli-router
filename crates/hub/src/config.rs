//! Application configuration types. Config is persisted in SQLite via
//! `ConfigRepository`; this module holds the domain types and validation.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_proxy_db")]
    pub proxy_db: PathBuf,
    #[serde(default = "default_pricing_db")]
    pub pricing_db: PathBuf,
    /// Upstream accounts and keys, in list order.
    #[serde(default)]
    pub credentials: Vec<CredentialConfig>,
    /// Model names clients can request, each served by ordered
    /// `(credential, upstream model)` targets. Wildcards resolve in list order.
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    /// Conversation-affinity hashing. Defaults to enabled with sensible header list.
    #[serde(default)]
    pub affinity: AffinityConfig,
    /// Quota rules; each `provider` names a credential.
    #[serde(default)]
    pub quota: Vec<QuotaRule>,
    /// Retry and timeout behaviour for upstream calls.
    #[serde(default)]
    pub router: RouterSettings,
}

impl Default for Config {
    /// The config an empty store loads as (same values as the serde defaults).
    fn default() -> Self {
        Self {
            port: default_port(),
            proxy_db: default_proxy_db(),
            pricing_db: default_pricing_db(),
            credentials: Vec::new(),
            models: Vec::new(),
            affinity: AffinityConfig::default(),
            quota: Vec::new(),
            router: RouterSettings::default(),
        }
    }
}

/// How the router retries transient failures and bounds upstream calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouterSettings {
    /// Extra attempts after a retryable failure (0–5).
    #[serde(default)]
    pub num_retries: u32,
    /// Per-attempt upstream timeout in seconds (1–3600); `None` = no limit.
    #[serde(default)]
    pub request_timeout_secs: Option<u64>,
}

/// Highest `RouterSettings::num_retries` accepted.
pub const MAX_RETRIES: u32 = 5;
/// Highest `RouterSettings::request_timeout_secs` accepted.
pub const MAX_REQUEST_TIMEOUT_SECS: u64 = 3600;

/// One upstream account or key: who the proxy is when it talks to that
/// upstream. Per-model settings (thinking, wire format) live on a
/// [`ModelTarget`], not here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialConfig {
    pub name: String,
    /// How far this credential participates. See [`ProviderMode`].
    #[serde(default)]
    pub mode: ProviderMode,
    pub kind: ProviderKind,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub anthropic_base_url: Option<String>,
    #[serde(default)]
    pub openai_base_url: Option<String>,
    /// Which of the configured endpoints the proxy may use. See [`FormatMode`].
    #[serde(default)]
    pub format_mode: FormatMode,
    /// MiniMax wire quirk: how thinking content is stripped from responses.
    #[serde(default)]
    pub thinking_mode: ThinkingMode,
    /// Max concurrent in-flight requests through this credential, shared by
    /// every model target that names it. `None` falls back to the routing default.
    #[serde(default)]
    pub max_concurrent: Option<usize>,
    /// Kimi wire quirk: drop no-op `bash` tool calls from Anthropic responses.
    #[serde(default)]
    pub sanitize_empty_tools: bool,
}

/// A model name clients can request (an exact name or a glob such as
/// `minimax-*`), served by an ordered list of targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub name: String,
    #[serde(default)]
    pub strategy: RoutingStrategy,
    pub targets: Vec<ModelTarget>,
}

/// One deployment behind a [`ModelEntry`]: which credential, which upstream
/// model to send it, and how that model is driven.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTarget {
    pub credential: String,
    /// Upstream model name. `"*"` passes the client's requested name through.
    pub model: String,
    #[serde(default)]
    pub thinking_level: ThinkingLevel,
    /// When true the level overrides whatever the client sent; when false it
    /// only fills in what the client omitted.
    #[serde(default)]
    pub thinking_force: bool,
    /// Forces the wire format for this model. `None` lets the credential's
    /// URLs and `format_mode` decide.
    #[serde(default)]
    pub format: Option<WireFormat>,
}

/// Whether a model name is a glob rather than an exact name.
pub fn is_wildcard_model_name(name: &str) -> bool {
    name.contains(['*', '?', '[', '{'])
}

/// Check a credential list and a model list together: the rules in the
/// design spec's "Validation" section.
pub fn validate_model_list(
    credentials: &[CredentialConfig],
    models: &[ModelEntry],
) -> Result<(), ConfigError> {
    let invalid = |msg: String| Err(ConfigError::Validation(msg));
    if credentials.is_empty() {
        return invalid("no credentials configured".into());
    }
    let mut credential_names = std::collections::HashSet::new();
    for c in credentials {
        if !credential_names.insert(c.name.as_str()) {
            return invalid(format!("duplicate credential name: {}", c.name));
        }
    }
    let mut model_names = std::collections::HashSet::new();
    for m in models {
        if m.name.is_empty() || m.name.chars().any(char::is_whitespace) {
            return invalid(format!(
                "invalid model name {:?}: must be non-empty with no whitespace",
                m.name
            ));
        }
        if !model_names.insert(m.name.as_str()) {
            return invalid(format!("duplicate model name: {}", m.name));
        }
        if is_wildcard_model_name(&m.name)
            && let Err(e) = globset::Glob::new(&m.name)
        {
            return invalid(format!("invalid model glob '{}': {e}", m.name));
        }
        if m.targets.is_empty() {
            return invalid(format!("model '{}' has no targets", m.name));
        }
        for (i, t) in m.targets.iter().enumerate() {
            if t.model.trim().is_empty() {
                return invalid(format!(
                    "model '{}' target {i} has no upstream model",
                    m.name
                ));
            }
            let credential = credentials
                .iter()
                .find(|c| c.name == t.credential)
                .ok_or_else(|| {
                    ConfigError::Validation(format!(
                        "model '{}' references unknown credential '{}'",
                        m.name, t.credential
                    ))
                })?;
            if credential.mode == ProviderMode::Disabled {
                return invalid(format!(
                    "model '{}' references disabled credential '{}'",
                    m.name, t.credential
                ));
            }
            if t.thinking_level != ThinkingLevel::Unset {
                let offered =
                    crate::adapters::providers::thinking::thinking_levels(credential.kind);
                if !offered.contains(&t.thinking_level) {
                    return invalid(format!(
                        "model '{}' target {i}: thinking_level '{}' is not offered by credential '{}' (kind {:?})",
                        m.name,
                        t.thinking_level.as_str(),
                        credential.name,
                        credential.kind,
                    ));
                }
            }
        }
    }
    Ok(())
}

/// How far a provider participates in the proxy.
///
/// `Disabled` providers are kept in config but wired to nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMode {
    /// Serves requests and reports account usage.
    #[default]
    Enabled,
    /// Reports account usage only. Never routed to, so its credentials are
    /// never spent — use it to keep watching a subscription you have parked.
    Monitor,
    /// Wired to nothing: no routing, no account usage.
    Disabled,
}

impl ProviderMode {
    /// Whether the proxy may send LLM requests to this provider.
    pub fn is_routable(self) -> bool {
        matches!(self, Self::Enabled)
    }

    /// Whether the proxy polls this provider's account usage.
    pub fn is_monitored(self) -> bool {
        matches!(self, Self::Enabled | Self::Monitor)
    }

    /// Wire and storage spelling. Also the value shown in the TUI.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Monitor => "monitor",
            Self::Disabled => "disabled",
        }
    }

    /// Parse a stored or wire value. Unknown input yields `None` so callers can
    /// reject it rather than silently defaulting.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "enabled" => Some(Self::Enabled),
            "monitor" => Some(Self::Monitor),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Anthropic,
    Zai,
    #[serde(alias = "deepseek")]
    DeepSeek,
    #[serde(alias = "openai")]
    OpenAi,
    Codex,
    Minimax,
    #[serde(alias = "kimi", alias = "moonshot")]
    Kimi,
    #[serde(alias = "opencode-go", alias = "opencode_go")]
    OpencodeGo,
    /// Meta Muse Code subscription via the Meta Model API.
    Muse,
}

impl ProviderKind {
    /// Every variant, in declaration order.
    pub const ALL: [ProviderKind; 9] = [
        ProviderKind::Anthropic,
        ProviderKind::Zai,
        ProviderKind::DeepSeek,
        ProviderKind::OpenAi,
        ProviderKind::Codex,
        ProviderKind::Minimax,
        ProviderKind::Kimi,
        ProviderKind::OpencodeGo,
        ProviderKind::Muse,
    ];

    /// Human-readable name for admin clients.
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "Anthropic",
            ProviderKind::Zai => "Z.ai",
            ProviderKind::DeepSeek => "DeepSeek",
            ProviderKind::OpenAi => "OpenAI",
            ProviderKind::Codex => "Codex",
            ProviderKind::Minimax => "MiniMax",
            ProviderKind::Kimi => "Kimi",
            ProviderKind::OpencodeGo => "OpenCode Go",
            ProviderKind::Muse => "Meta Muse Code",
        }
    }

    /// `AuthPayload` type tags that make sense for this kind, per
    /// `docs/specs/provider-config.md` §4. `passthrough`, `api_key` and
    /// `bearer` apply everywhere; the OAuth flavours only where the upstream
    /// issues those tokens. Muse's device login mints a `bearer` key.
    pub fn auth_types(self) -> &'static [&'static str] {
        const BASIC: &[&str] = &["passthrough", "api_key", "bearer"];
        match self {
            ProviderKind::Anthropic => &["passthrough", "api_key", "bearer", "anthropic_oauth"],
            ProviderKind::OpenAi | ProviderKind::Codex => &[
                "passthrough",
                "api_key",
                "bearer",
                "openai_oauth",
                "codex_auto",
            ],
            ProviderKind::Zai
            | ProviderKind::DeepSeek
            | ProviderKind::Minimax
            | ProviderKind::Kimi
            | ProviderKind::OpencodeGo
            | ProviderKind::Muse => BASIC,
        }
    }

    /// Whether `CredentialConfig::thinking_mode` has any effect.
    pub fn supports_thinking_mode(self) -> bool {
        self == ProviderKind::Minimax
    }

    /// Whether `CredentialConfig::format_mode` has any effect. Codex always
    /// speaks the OpenAI Responses API, so a format policy is inert there.
    pub fn supports_format_mode(self) -> bool {
        self != ProviderKind::Codex
    }

    /// Whether `CredentialConfig::sanitize_empty_tools` has any effect.
    pub fn supports_sanitize_empty_tools(self) -> bool {
        self == ProviderKind::Kimi
    }

    /// Interactive sign-in flow the admin API offers for this kind. Codex
    /// shares `openai_oauth`: `/admin/oauth/openai/*` imports the ChatGPT
    /// token cached by `codex login`, which is the token Codex itself uses.
    pub fn login_flow(self) -> Option<&'static str> {
        match self {
            ProviderKind::Anthropic => Some("anthropic_oauth"),
            ProviderKind::OpenAi | ProviderKind::Codex => Some("openai_oauth"),
            ProviderKind::Muse => Some("muse_device"),
            ProviderKind::Zai
            | ProviderKind::DeepSeek
            | ProviderKind::Minimax
            | ProviderKind::Kimi
            | ProviderKind::OpencodeGo => None,
        }
    }

    /// Default model for the admin connectivity test, if there is an obvious
    /// cheap one.
    pub fn suggested_test_model(self) -> Option<&'static str> {
        match self {
            ProviderKind::Anthropic => Some("claude-3-5-haiku-latest"),
            ProviderKind::Zai => Some("glm-4.5-air"),
            ProviderKind::DeepSeek => Some("deepseek-chat"),
            ProviderKind::OpenAi => Some("gpt-4o-mini"),
            ProviderKind::Kimi => Some("kimi-k2-0711-preview"),
            ProviderKind::Codex
            | ProviderKind::Minimax
            | ProviderKind::OpencodeGo
            | ProviderKind::Muse => None,
        }
    }
}

/// Which wire format(s) the proxy is allowed to use when talking to this
/// provider, regardless of how many endpoint URLs are configured.
///
/// `Both` (the default) lets the client's format decide, so a request passes
/// through untranslated whenever the provider serves that format. Pinning a
/// single format forces translation for clients speaking the other one —
/// useful when one of an upstream's two endpoints is buggy. MiniMax is the
/// motivating case: its OpenAI endpoint splits thinking from answer on the
/// `</think>` tag while the model routinely emits the answer's first
/// characters *before* that tag, so they vanish into `reasoning_content`.
/// Pinning MiniMax to `Anthropic` routes every client onto the endpoint that
/// splits correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FormatMode {
    /// Use whichever configured endpoint matches the client's format.
    #[default]
    Both,
    /// Always talk Anthropic upstream; translate OpenAI clients.
    Anthropic,
    /// Always talk OpenAI upstream; translate Anthropic clients.
    #[serde(alias = "openai")]
    OpenAi,
}

/// The wire format used to talk to an upstream for one specific model.
/// `Responses` is the OpenAI Responses API (`/responses`), which the proxy
/// only ever speaks upstream — clients never send it.
///
/// Serialized as exactly `anthropic`, `openai` or `responses`. That is
/// deliberately not [`FormatMode`]'s spelling set: serde's default snake_case
/// would turn `OpenAi` into `open_ai`, so the rename is explicit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireFormat {
    Anthropic,
    OpenAi,
    Responses,
}

/// How hard the upstream model should think, chosen per provider from the
/// closed list its API actually supports (see
/// `adapters::providers::thinking::thinking_levels`).
///
/// `Unset` means the proxy sends nothing and the upstream default applies.
/// The variants are a union across providers — no single provider offers all
/// of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    #[default]
    Unset,
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
    Adaptive,
}

impl ThinkingLevel {
    /// Wire and storage spelling. Also the value shown in the TUI and accepted
    /// by the admin API.
    pub fn as_str(self) -> &'static str {
        match self {
            ThinkingLevel::Unset => "unset",
            ThinkingLevel::Off => "off",
            ThinkingLevel::Minimal => "minimal",
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
            ThinkingLevel::XHigh => "xhigh",
            ThinkingLevel::Max => "max",
            ThinkingLevel::Adaptive => "adaptive",
        }
    }

    /// Parse a stored or wire value. Unknown input yields `None` so callers can
    /// reject it rather than silently defaulting.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unset" | "" => Some(ThinkingLevel::Unset),
            "off" => Some(ThinkingLevel::Off),
            "minimal" => Some(ThinkingLevel::Minimal),
            "low" => Some(ThinkingLevel::Low),
            "medium" => Some(ThinkingLevel::Medium),
            "high" => Some(ThinkingLevel::High),
            "xhigh" => Some(ThinkingLevel::XHigh),
            "max" => Some(ThinkingLevel::Max),
            "adaptive" => Some(ThinkingLevel::Adaptive),
            _ => None,
        }
    }
}

/// Controls how MiniMax thinking/reasoning content is stripped from responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    /// Strip 思绪...半数 tags from content, but keep reasoning_content and
    /// reasoning_details fields intact so clients can display them.
    #[default]
    SplitOnly,
    /// Strip all thinking content: tags, reasoning_content, reasoning_details.
    StripAll,
}

/// How the proxy authenticates *to* the upstream when forwarding a request.
///
/// `Passthrough` keeps the client's incoming auth headers intact — this is the
/// default and matches the Phase 0 behaviour. The other variants strip
/// incoming `x-api-key`/`authorization` and inject the configured value.
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthConfig {
    #[default]
    Passthrough,
    ApiKey {
        value: String,
    },
    Bearer {
        value: String,
    },
    /// Full Anthropic OAuth session. The proxy auto-refreshes the access token
    /// before expiry using the refresh token, and retries once on 401.
    #[serde(rename = "anthropic_oauth")]
    AnthropicOAuth {
        access_token: String,
        refresh_token: String,
        /// Unix epoch millis when the access token expires.
        expires_at_ms: u64,
    },
    /// OpenAI OAuth session. Same refresh semantics as AnthropicOAuth.
    #[serde(rename = "openai_oauth")]
    OpenAiOAuth {
        access_token: String,
        refresh_token: String,
        /// Unix epoch millis when the access token expires.
        expires_at_ms: u64,
    },
    /// Auto-read tokens from `~/.codex/auth.json` (Codex CLI cache).
    /// The proxy reads the file at startup and during background refresh.
    /// No tokens are stored in the config DB.
    #[serde(rename = "codex_auto")]
    CodexAuto,
}

// Manual Debug to keep secrets out of logs. The derived Debug would print
// every API key / OAuth token verbatim — anything that debug-prints a Config
// (e.g. tracing::info!(?cfg)) would leak credentials to log files.
impl std::fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const REDACTED: &str = "<redacted>";
        match self {
            AuthConfig::Passthrough => f.debug_tuple("Passthrough").finish(),
            AuthConfig::ApiKey { .. } => {
                f.debug_struct("ApiKey").field("value", &REDACTED).finish()
            }
            AuthConfig::Bearer { .. } => {
                f.debug_struct("Bearer").field("value", &REDACTED).finish()
            }
            AuthConfig::AnthropicOAuth { expires_at_ms, .. } => f
                .debug_struct("AnthropicOAuth")
                .field("access_token", &REDACTED)
                .field("refresh_token", &REDACTED)
                .field("expires_at_ms", expires_at_ms)
                .finish(),
            AuthConfig::OpenAiOAuth { expires_at_ms, .. } => f
                .debug_struct("OpenAiOAuth")
                .field("access_token", &REDACTED)
                .field("refresh_token", &REDACTED)
                .field("expires_at_ms", expires_at_ms)
                .finish(),
            AuthConfig::CodexAuto => f.debug_tuple("CodexAuto").finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    /// Always try the first target, then the rest in order on 5xx/error.
    #[default]
    Failover,
    /// Round-robin across all targets in the pool. On 429/5xx, skip and
    /// try next with cooldown.
    RoundRobin,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaRule {
    pub provider: String,
    pub window: String,
    #[serde(default)]
    pub max_requests: Option<u64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default = "default_warn_pct")]
    pub warn_pct: u8,
}

fn default_warn_pct() -> u8 {
    80
}

impl QuotaRule {
    pub fn to_domain(&self) -> Result<crate::domain::quota::QuotaConfig, ConfigError> {
        let window = crate::domain::quota::parse_window(&self.window)
            .map_err(|e| ConfigError::InvalidQuota(format!("provider {}: {e}", self.provider)))?;
        if self.warn_pct > 100 {
            return Err(ConfigError::InvalidQuota(format!(
                "provider {}: warn_pct must be 0..=100",
                self.provider
            )));
        }
        Ok(crate::domain::quota::QuotaConfig {
            provider: self.provider.clone(),
            window,
            max_requests: self.max_requests,
            max_input_tokens: self.max_input_tokens,
            max_output_tokens: self.max_output_tokens,
            warn_pct: self.warn_pct,
        })
    }
}

/// Affinity hashing config — controls how requests are pinned to upstream keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AffinityConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_affinity_headers")]
    pub headers: Vec<String>,
}

impl Default for AffinityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            headers: default_affinity_headers(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_affinity_headers() -> Vec<String> {
    vec![
        "x-session-id".to_string(),
        "anthropic-session-id".to_string(),
    ]
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("config validation: {0}")]
    Validation(String),
    #[error("invalid quota: {0}")]
    InvalidQuota(String),
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        validate_model_list(&self.credentials, &self.models)?;
        if self.router.num_retries > MAX_RETRIES {
            return Err(ConfigError::Validation(format!(
                "num_retries must be 0..={MAX_RETRIES}"
            )));
        }
        if let Some(t) = self.router.request_timeout_secs
            && !(1..=MAX_REQUEST_TIMEOUT_SECS).contains(&t)
        {
            return Err(ConfigError::Validation(format!(
                "request_timeout_secs must be 1..={MAX_REQUEST_TIMEOUT_SECS}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
fn parse_kind(s: &str) -> Option<ProviderKind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "anthropic" => Some(ProviderKind::Anthropic),
        "zai" | "z.ai" | "z-ai" => Some(ProviderKind::Zai),
        "deepseek" | "deep-seek" => Some(ProviderKind::DeepSeek),
        "openai" | "open_ai" => Some(ProviderKind::OpenAi),
        "codex" => Some(ProviderKind::Codex),
        "kimi" | "moonshot" => Some(ProviderKind::Kimi),
        "opencode_go" | "opencode-go" => Some(ProviderKind::OpencodeGo),
        "muse" => Some(ProviderKind::Muse),
        _ => None,
    }
}

fn default_port() -> u16 {
    8787
}

fn default_proxy_db() -> PathBuf {
    home().join(".local/share/cli-router/proxy.db")
}

fn default_pricing_db() -> PathBuf {
    home().join(".local/share/cli-router/pricing.db")
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(name: &str, kind: ProviderKind, mode: ProviderMode) -> CredentialConfig {
        CredentialConfig {
            name: name.into(),
            mode,
            kind,
            auth: AuthConfig::Passthrough,
            anthropic_base_url: None,
            openai_base_url: None,
            format_mode: FormatMode::Both,
            thinking_mode: ThinkingMode::SplitOnly,
            max_concurrent: None,
            sanitize_empty_tools: false,
        }
    }

    fn target(credential: &str, model: &str) -> ModelTarget {
        ModelTarget {
            credential: credential.into(),
            model: model.into(),
            thinking_level: ThinkingLevel::Unset,
            thinking_force: false,
            format: None,
        }
    }

    fn entry(name: &str, targets: Vec<ModelTarget>) -> ModelEntry {
        ModelEntry {
            name: name.into(),
            strategy: RoutingStrategy::Failover,
            targets,
        }
    }

    fn one_credential() -> Vec<CredentialConfig> {
        vec![credential(
            "a",
            ProviderKind::Anthropic,
            ProviderMode::Enabled,
        )]
    }

    fn validation_message(credentials: &[CredentialConfig], models: &[ModelEntry]) -> String {
        validate_model_list(credentials, models)
            .expect_err("expected a validation error")
            .to_string()
    }

    #[test]
    fn validate_model_list_rejects_empty_and_whitespace_names() {
        for bad in ["", "two words", " lead"] {
            let msg = validation_message(&one_credential(), &[entry(bad, vec![target("a", "m")])]);
            assert!(msg.contains("invalid model name"), "{bad:?}: {msg}");
        }
    }

    #[test]
    fn validate_model_list_rejects_duplicate_model_names() {
        let models = [
            entry("smart", vec![target("a", "m")]),
            entry("smart", vec![target("a", "n")]),
        ];
        assert!(validation_message(&one_credential(), &models).contains("duplicate model name"));
    }

    #[test]
    fn validate_model_list_rejects_unknown_credential() {
        let models = [entry("smart", vec![target("ghost", "m")])];
        let msg = validation_message(&one_credential(), &models);
        assert!(msg.contains("unknown credential 'ghost'"), "{msg}");
    }

    #[test]
    fn validate_model_list_rejects_disabled_credential_but_accepts_monitor() {
        let credentials = [
            credential("off", ProviderKind::Anthropic, ProviderMode::Disabled),
            credential("watch", ProviderKind::Anthropic, ProviderMode::Monitor),
            credential("on", ProviderKind::Anthropic, ProviderMode::Enabled),
        ];
        let msg = validation_message(&credentials, &[entry("smart", vec![target("off", "m")])]);
        assert!(msg.contains("disabled credential 'off'"), "{msg}");

        let ok = [entry(
            "smart",
            vec![target("watch", "m"), target("on", "m")],
        )];
        assert!(validate_model_list(&credentials, &ok).is_ok());
    }

    #[test]
    fn validate_model_list_rejects_thinking_level_outside_the_kinds_list() {
        let mut t = target("ds", "deepseek-chat");
        t.thinking_level = ThinkingLevel::Low; // DeepSeek offers only high/max
        let credentials = [credential(
            "ds",
            ProviderKind::DeepSeek,
            ProviderMode::Enabled,
        )];
        let msg = validation_message(&credentials, &[entry("deepseek", vec![t.clone()])]);
        assert!(msg.contains("thinking_level 'low'"), "{msg}");

        t.thinking_level = ThinkingLevel::High;
        assert!(validate_model_list(&credentials, &[entry("deepseek", vec![t])]).is_ok());
    }

    #[test]
    fn validate_model_list_rejects_invalid_glob() {
        let models = [entry("claude-[", vec![target("a", "*")])];
        assert!(validation_message(&one_credential(), &models).contains("invalid model glob"));
    }

    #[test]
    fn validate_model_list_rejects_zero_credentials() {
        let msg = validation_message(&[], &[]);
        assert!(msg.contains("no credentials"), "{msg}");
    }

    #[test]
    fn validate_model_list_rejects_a_model_without_targets_or_upstream_model() {
        let msg = validation_message(&one_credential(), &[entry("smart", vec![])]);
        assert!(msg.contains("no targets"), "{msg}");
        let msg = validation_message(&one_credential(), &[entry("smart", vec![target("a", " ")])]);
        assert!(msg.contains("no upstream model"), "{msg}");
    }

    #[test]
    fn validate_model_list_treats_braces_as_a_glob() {
        let models = [entry("claude-{opus", vec![target("a", "*")])];
        assert!(validation_message(&one_credential(), &models).contains("invalid model glob"));
        let ok = [entry("claude-{opus,sonnet}", vec![target("a", "*")])];
        assert!(validate_model_list(&one_credential(), &ok).is_ok());
    }

    #[test]
    fn validate_model_list_accepts_wildcard_name_with_passthrough_model() {
        let models = [
            entry("minimax-*", vec![target("a", "*")]),
            entry("*", vec![target("a", "*")]),
        ];
        assert!(validate_model_list(&one_credential(), &models).is_ok());
    }

    #[test]
    fn model_target_serializes_format_as_the_wire_spelling() {
        let mut t = target("og", "*");
        t.format = Some(WireFormat::OpenAi);
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["format"], "openai");
        let back: ModelTarget = serde_json::from_value(json).unwrap();
        assert_eq!(back, t);

        let minimal: ModelTarget =
            serde_json::from_str(r#"{"credential":"a","model":"m"}"#).unwrap();
        assert_eq!(minimal, target("a", "m"), "optional fields default");
        for (wire, want) in [
            ("anthropic", WireFormat::Anthropic),
            ("responses", WireFormat::Responses),
        ] {
            let t: ModelTarget = serde_json::from_str(&format!(
                r#"{{"credential":"a","model":"m","format":"{wire}"}}"#
            ))
            .unwrap();
            assert_eq!(t.format, Some(want));
        }
    }

    #[test]
    fn auth_config_debug_redacts_secrets() {
        let cases = [
            AuthConfig::ApiKey {
                value: "sk-leak-apikey".into(),
            },
            AuthConfig::Bearer {
                value: "sk-leak-bearer".into(),
            },
            AuthConfig::AnthropicOAuth {
                access_token: "sk-leak-access".into(),
                refresh_token: "sk-leak-refresh".into(),
                expires_at_ms: 1_700_000_000_000,
            },
            AuthConfig::OpenAiOAuth {
                access_token: "sk-leak-oai-access".into(),
                refresh_token: "sk-leak-oai-refresh".into(),
                expires_at_ms: 1_700_000_000_000,
            },
        ];
        for auth in &cases {
            let s = format!("{auth:?}");
            assert!(!s.contains("sk-leak"), "debug leaked secret: {s}");
            assert!(s.contains("redacted"), "debug should mark redaction: {s}");
        }

        // Sanity: Passthrough has nothing to redact and non-secret fields stay visible.
        assert_eq!(format!("{:?}", AuthConfig::Passthrough), "Passthrough");
        let oauth = AuthConfig::AnthropicOAuth {
            access_token: "x".into(),
            refresh_token: "y".into(),
            expires_at_ms: 42,
        };
        assert!(format!("{oauth:?}").contains("expires_at_ms: 42"));
    }

    #[test]
    fn parse_kind_accepts_aliases() {
        assert_eq!(parse_kind("anthropic"), Some(ProviderKind::Anthropic));
        assert_eq!(parse_kind("ANTHROPIC"), Some(ProviderKind::Anthropic));
        assert_eq!(parse_kind("zai"), Some(ProviderKind::Zai));
        assert_eq!(parse_kind("Z.AI"), Some(ProviderKind::Zai));
        assert_eq!(parse_kind("z-ai"), Some(ProviderKind::Zai));
        assert_eq!(parse_kind("openai"), Some(ProviderKind::OpenAi));
    }

    #[test]
    fn parse_kind_accepts_deepseek_aliases() {
        assert_eq!(parse_kind("deepseek"), Some(ProviderKind::DeepSeek));
        assert_eq!(parse_kind("deep-seek"), Some(ProviderKind::DeepSeek));
        assert_eq!(parse_kind("DEEPSEEK"), Some(ProviderKind::DeepSeek));
    }

    #[test]
    fn parse_kind_accepts_openai_aliases() {
        assert_eq!(parse_kind("openai"), Some(ProviderKind::OpenAi));
        assert_eq!(parse_kind("open_ai"), Some(ProviderKind::OpenAi));
        assert_eq!(parse_kind("OpenAI"), Some(ProviderKind::OpenAi));
    }

    #[test]
    fn parse_kind_accepts_codex() {
        assert_eq!(parse_kind("codex"), Some(ProviderKind::Codex));
        assert_eq!(parse_kind("CODEX"), Some(ProviderKind::Codex));
        assert_eq!(parse_kind("Codex"), Some(ProviderKind::Codex));
    }

    #[test]
    fn provider_kind_deserializes_kimi_aliases() {
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"kimi\"").unwrap(),
            ProviderKind::Kimi
        );
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"moonshot\"").unwrap(),
            ProviderKind::Kimi
        );
    }

    #[test]
    fn parse_kind_accepts_kimi_aliases() {
        assert_eq!(parse_kind("kimi"), Some(ProviderKind::Kimi));
        assert_eq!(parse_kind("moonshot"), Some(ProviderKind::Kimi));
        assert_eq!(parse_kind("KIMI"), Some(ProviderKind::Kimi));
    }

    #[test]
    fn parse_kind_accepts_opencode_go_aliases() {
        assert_eq!(parse_kind("opencode_go"), Some(ProviderKind::OpencodeGo));
        assert_eq!(parse_kind("muse"), Some(ProviderKind::Muse));
        assert_eq!(parse_kind("opencode-go"), Some(ProviderKind::OpencodeGo));
        assert_eq!(parse_kind("OPENCODE_GO"), Some(ProviderKind::OpencodeGo));
    }

    #[test]
    fn provider_kind_deserializes_opencode_go_aliases() {
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"opencode_go\"").unwrap(),
            ProviderKind::OpencodeGo
        );
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"opencode-go\"").unwrap(),
            ProviderKind::OpencodeGo
        );
    }

    #[test]
    fn monitor_mode_is_watched_but_not_routed() {
        assert!(!ProviderMode::Monitor.is_routable());
        assert!(ProviderMode::Monitor.is_monitored());
    }

    #[test]
    fn quota_invalid_window_string_errors_at_conversion() {
        let rule = QuotaRule {
            provider: "anthropic".into(),
            window: "not-valid".into(),
            max_requests: None,
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 80,
        };
        let err = rule.to_domain().unwrap_err();
        assert!(format!("{err}").contains("anthropic"));
    }

    #[test]
    fn quota_warn_pct_over_100_errors_at_conversion() {
        let rule = QuotaRule {
            provider: "zai".into(),
            window: "rolling:1h".into(),
            max_requests: Some(10),
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 101,
        };
        let err = rule.to_domain().unwrap_err();
        assert!(format!("{err}").contains("warn_pct"));
    }

    #[test]
    fn codex_auto_auth_debug_does_not_leak() {
        let auth = AuthConfig::CodexAuto;
        let s = format!("{auth:?}");
        assert_eq!(s, "CodexAuto");
    }

    #[test]
    fn credential_config_defaults_optional_fields() {
        let json = r#"{"name":"moonshot","kind":"kimi"}"#;
        let c: CredentialConfig = serde_json::from_str(json).unwrap();
        assert_eq!(c.mode, ProviderMode::Enabled);
        assert_eq!(c.thinking_mode, ThinkingMode::SplitOnly);
        assert_eq!(c.max_concurrent, None);
        assert!(!c.sanitize_empty_tools);
    }

    #[test]
    fn credential_config_deserializes_every_field() {
        let json = r#"{"name":"m","kind":"minimax","mode":"monitor","thinking_mode":"strip_all",
            "max_concurrent":64,"sanitize_empty_tools":true}"#;
        let c: CredentialConfig = serde_json::from_str(json).unwrap();
        assert_eq!(c.mode, ProviderMode::Monitor);
        assert_eq!(c.thinking_mode, ThinkingMode::StripAll);
        assert_eq!(c.max_concurrent, Some(64));
        assert!(c.sanitize_empty_tools);
    }

    fn model_list_cfg() -> Config {
        Config {
            port: 8787,
            proxy_db: PathBuf::new(),
            pricing_db: PathBuf::new(),
            credentials: one_credential(),
            models: vec![entry("smart", vec![target("a", "m")])],
            affinity: AffinityConfig::default(),
            quota: vec![],
            router: Default::default(),
        }
    }

    #[test]
    fn config_validate_checks_the_model_list() {
        assert!(model_list_cfg().validate().is_ok());
        let mut cfg = model_list_cfg();
        cfg.models[0].targets[0].credential = "ghost".into();
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("unknown credential 'ghost'"), "{err}");
        let mut cfg = model_list_cfg();
        cfg.credentials.clear();
        assert!(
            cfg.validate()
                .unwrap_err()
                .to_string()
                .contains("no credentials")
        );
    }

    #[test]
    fn config_with_credentials_but_no_models_is_valid() {
        let mut cfg = model_list_cfg();
        cfg.models.clear();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn models_and_router_default_when_absent_from_json() {
        let cfg: Config = serde_json::from_str(r#"{"credentials":[]}"#).unwrap();
        assert!(cfg.models.is_empty());
        assert_eq!(cfg.router, RouterSettings::default());
        assert_eq!(cfg.router.num_retries, 0);
        assert_eq!(cfg.router.request_timeout_secs, None);
    }

    #[test]
    fn router_settings_are_range_checked() {
        let with = |num_retries, request_timeout_secs| {
            let mut cfg = model_list_cfg();
            cfg.router = RouterSettings {
                num_retries,
                request_timeout_secs,
            };
            cfg.validate().map_err(|e| e.to_string())
        };
        assert!(with(5, Some(1)).is_ok());
        assert!(with(0, Some(3600)).is_ok());
        assert!(with(6, None).unwrap_err().contains("num_retries"));
        assert!(
            with(0, Some(0))
                .unwrap_err()
                .contains("request_timeout_secs")
        );
        assert!(
            with(0, Some(3601))
                .unwrap_err()
                .contains("request_timeout_secs")
        );
    }
}
