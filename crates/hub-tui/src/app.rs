//! TUI state: current view, modal overlay, cached responses, selection cursors.
//!
//! Pure data + a few transition helpers. Network calls happen in `main.rs`'s
//! event loop and the results are fed back via `AppState::set_*` setters.

use hub_api::{
    AuthPayload, ConfigPayload, CredentialPayload, QuotaStatusListDto, RecentRequestsResponse,
    StatusResponse, TestProviderResponse, UsageSummaryResponse,
};

/// Whether the TUI is connected to a running proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
    Connected,
    ProxyRequired,
    /// No valid session: the login form fills the screen.
    Login,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginField {
    ServerUrl,
    Username,
    Password,
}

impl LoginField {
    pub fn next(self) -> Self {
        match self {
            Self::ServerUrl => Self::Username,
            Self::Username => Self::Password,
            Self::Password => Self::ServerUrl,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::ServerUrl => Self::Password,
            Self::Username => Self::ServerUrl,
            Self::Password => Self::Username,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginForm {
    pub server_url: String,
    pub username: String,
    pub password: String,
    pub focus: LoginField,
    pub error: Option<String>,
}

impl LoginForm {
    pub fn new(server_url: String) -> Self {
        Self {
            server_url,
            username: String::new(),
            password: String::new(),
            focus: LoginField::Username,
            error: None,
        }
    }

    pub fn field_mut(&mut self) -> &mut String {
        match self.focus {
            LoginField::ServerUrl => &mut self.server_url,
            LoginField::Username => &mut self.username,
            LoginField::Password => &mut self.password,
        }
    }
}

/// Sub-sections within the Config tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSection {
    Credentials,
    /// Read-only: the model list is edited in the web UI.
    Models,
    Quotas,
    Settings,
}

impl ConfigSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Credentials => "Credentials",
            Self::Models => "Models",
            Self::Quotas => "Quotas",
            Self::Settings => "Settings",
        }
    }

    pub const ALL: &[ConfigSection] = &[
        ConfigSection::Credentials,
        ConfigSection::Models,
        ConfigSection::Quotas,
        ConfigSection::Settings,
    ];

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Status,
    Config,
    Requests,
    Usage,
    Account,
}

impl View {
    pub fn label(self) -> &'static str {
        match self {
            View::Status => "Status",
            View::Config => "Config",
            View::Requests => "Requests",
            View::Usage => "Usage",
            View::Account => "Account",
        }
    }
}

pub const ALL_VIEWS: &[View] = &[
    View::Status,
    View::Config,
    View::Requests,
    View::Usage,
    View::Account,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangePreset {
    Today,
    D7,
    D30,
    All,
}

impl RangePreset {
    pub fn label(self) -> &'static str {
        match self {
            RangePreset::Today => "Today",
            RangePreset::D7 => "7d",
            RangePreset::D30 => "30d",
            RangePreset::All => "All",
        }
    }

    /// Resolve the preset to an inclusive `(from_ms, to_ms)` window using the
    /// supplied "now" (epoch ms in local timezone). Splitting `now` out makes
    /// this trivially testable with deterministic times.
    pub fn to_range(self, now_ms: i64, local_midnight_ms: i64) -> (i64, i64) {
        const DAY_MS: i64 = 86_400_000;
        match self {
            RangePreset::Today => (local_midnight_ms, now_ms),
            RangePreset::D7 => (now_ms - 7 * DAY_MS, now_ms),
            RangePreset::D30 => (now_ms - 30 * DAY_MS, now_ms),
            RangePreset::All => (0, now_ms),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UsagePaneState {
    pub range_preset: Option<RangePreset>,
    pub summary: Option<UsageSummaryResponse>,
    pub table_offset: usize,
    pub last_error: Option<String>,
    pub loading: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AccountPaneState {
    pub usage: Option<hub_api::AccountUsageResponse>,
    pub last_error: Option<String>,
    pub loading: bool,
    pub scroll_offset: usize,
}

#[derive(Debug, Clone)]
pub struct RequestsPaneState {
    /// Currently loaded items.
    pub items: Vec<hub_api::RecentRequestItem>,
    /// Total row count in the database (for pagination indicator).
    pub total_count: u64,
    /// Index of the highlighted row within `items`.
    pub selected: usize,
    /// Vertical scroll offset for the visible viewport.
    pub scroll_offset: usize,
    /// Backend offset – how many rows we have fetched so far.
    pub fetched_offset: usize,
    /// Number of rows per backend fetch (page size).
    pub page_size: u32,
    /// Last error from the API, if any.
    pub last_error: Option<String>,
    /// Whether a fetch is in progress.
    pub loading: bool,
}

impl Default for RequestsPaneState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            total_count: 0,
            selected: 0,
            scroll_offset: 0,
            fetched_offset: 0,
            page_size: 50,
            last_error: None,
            loading: false,
        }
    }
}

impl RequestsPaneState {
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Whether more items can be fetched from the backend.
    pub fn has_more(&self) -> bool {
        (self.items.len() as u64) < self.total_count
    }
}

#[derive(Debug, Clone)]
pub enum Modal {
    None,
    TestProvider(TestProviderModal),
    ProviderForm(ProviderFormModal),
    DeleteConfirm(DeleteConfirmModal),
    Help,
    QuotaForm(QuotaFormModal),
}

/// Action exposed as a clickable button on the Credentials section toolbar.
/// Mirrors the existing keyboard shortcuts so mouse and keyboard stay in sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAction {
    Add,
    Edit,
    Delete,
    Test,
    Refresh,
}

impl ProviderAction {
    pub fn label(self) -> &'static str {
        match self {
            ProviderAction::Add => "[ Add ]",
            ProviderAction::Edit => "[ Edit ]",
            ProviderAction::Delete => "[ Delete ]",
            ProviderAction::Test => "[ Test ]",
            ProviderAction::Refresh => "[ Refresh ]",
        }
    }
}

pub const PROVIDER_TOOLBAR: &[ProviderAction] = &[
    ProviderAction::Add,
    ProviderAction::Edit,
    ProviderAction::Delete,
    ProviderAction::Test,
    ProviderAction::Refresh,
];

/// Joiner rendered between toolbar buttons. Hit-test math depends on this
/// matching the renderer exactly.
pub const PROVIDER_TOOLBAR_GAP: &str = "  ";

#[derive(Debug, Clone)]
pub struct TestProviderModal {
    pub credential_name: String,
    pub model_input: String,
    pub state: TestState,
}

#[derive(Debug, Clone)]
pub enum TestState {
    Editing,
    InFlight,
    Done(TestProviderResponse),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthInputKind {
    ApiKey,
    Bearer,
    /// Triggers the OAuth paste flow against Anthropic — final stored auth
    /// is `Bearer { value: <access_token> }`, but selecting this kind in
    /// the modal initiates the browser dance instead of asking for a
    /// pasted value.
    OAuthAnthropic,
    /// Same OAuth flow but for OpenAI providers.
    OAuthOpenAi,
    /// Meta Muse Code device login: the user approves a code in the browser
    /// with their Meta web account; stored auth becomes `Bearer` with the
    /// minted subscription key.
    LoginMuse,
}

impl AuthInputKind {
    pub fn label(self) -> &'static str {
        match self {
            AuthInputKind::ApiKey => "api_key",
            AuthInputKind::Bearer => "bearer",
            AuthInputKind::OAuthAnthropic => "oauth (anthropic)",
            AuthInputKind::OAuthOpenAi => "oauth (openai)",
            AuthInputKind::LoginMuse => "login (muse)",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            AuthInputKind::ApiKey => AuthInputKind::Bearer,
            AuthInputKind::Bearer => AuthInputKind::OAuthAnthropic,
            AuthInputKind::OAuthAnthropic => AuthInputKind::OAuthOpenAi,
            AuthInputKind::OAuthOpenAi => AuthInputKind::LoginMuse,
            AuthInputKind::LoginMuse => AuthInputKind::ApiKey,
        }
    }

    pub fn cycle_back(self) -> Self {
        match self {
            AuthInputKind::ApiKey => AuthInputKind::LoginMuse,
            AuthInputKind::Bearer => AuthInputKind::ApiKey,
            AuthInputKind::OAuthAnthropic => AuthInputKind::Bearer,
            AuthInputKind::OAuthOpenAi => AuthInputKind::OAuthAnthropic,
            AuthInputKind::LoginMuse => AuthInputKind::OAuthOpenAi,
        }
    }

    /// Kinds that run a browser login instead of taking a pasted value.
    pub fn is_browser_login(self) -> bool {
        matches!(
            self,
            AuthInputKind::OAuthAnthropic | AuthInputKind::OAuthOpenAi | AuthInputKind::LoginMuse
        )
    }

    pub fn from_payload(a: &AuthPayload) -> Self {
        match a {
            AuthPayload::ApiKey { .. } => AuthInputKind::ApiKey,
            AuthPayload::Bearer { .. } => AuthInputKind::Bearer,
            AuthPayload::AnthropicOAuth { .. } => AuthInputKind::OAuthAnthropic,
            AuthPayload::OpenAiOAuth { .. } => AuthInputKind::OAuthOpenAi,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Anthropic,
    Zai,
    DeepSeek,
    OpenAi,
    Codex,
    Minimax,
    Kimi,
    OpencodeGo,
    Muse,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Zai => "zai",
            ProviderKind::DeepSeek => "deepseek",
            ProviderKind::OpenAi => "openai",
            ProviderKind::Codex => "codex",
            ProviderKind::Minimax => "minimax",
            ProviderKind::Kimi => "kimi",
            ProviderKind::OpencodeGo => "opencode_go",
            ProviderKind::Muse => "muse",
        }
    }
    pub fn cycle_next(self) -> Self {
        match self {
            ProviderKind::Anthropic => ProviderKind::Zai,
            ProviderKind::Zai => ProviderKind::DeepSeek,
            ProviderKind::DeepSeek => ProviderKind::OpenAi,
            ProviderKind::OpenAi => ProviderKind::Codex,
            ProviderKind::Codex => ProviderKind::Minimax,
            ProviderKind::Minimax => ProviderKind::Kimi,
            ProviderKind::Kimi => ProviderKind::OpencodeGo,
            ProviderKind::OpencodeGo => ProviderKind::Muse,
            ProviderKind::Muse => ProviderKind::Anthropic,
        }
    }
    pub fn cycle_prev(self) -> Self {
        match self {
            ProviderKind::Anthropic => ProviderKind::Muse,
            ProviderKind::Muse => ProviderKind::OpencodeGo,
            ProviderKind::Zai => ProviderKind::Anthropic,
            ProviderKind::DeepSeek => ProviderKind::Zai,
            ProviderKind::OpenAi => ProviderKind::DeepSeek,
            ProviderKind::Codex => ProviderKind::OpenAi,
            ProviderKind::Minimax => ProviderKind::Codex,
            ProviderKind::Kimi => ProviderKind::Minimax,
            ProviderKind::OpencodeGo => ProviderKind::Kimi,
        }
    }
    pub fn from_str_or_default(s: &str) -> Self {
        match s {
            "zai" => ProviderKind::Zai,
            "deepseek" => ProviderKind::DeepSeek,
            "openai" => ProviderKind::OpenAi,
            "codex" => ProviderKind::Codex,
            "minimax" => ProviderKind::Minimax,
            "kimi" | "moonshot" => ProviderKind::Kimi,
            "opencode_go" | "opencode-go" => ProviderKind::OpencodeGo,
            "muse" => ProviderKind::Muse,
            _ => ProviderKind::Anthropic,
        }
    }

    /// Default endpoint URLs for this provider kind, as
    /// `(anthropic_base_url, openai_base_url)`. Mirrors
    /// `hub::adapters::providers::upstream::default_urls` (kept in sync
    /// manually — `proxy-tui` does not depend on the `proxy` crate).
    pub fn default_urls(self) -> (Option<&'static str>, Option<&'static str>) {
        match self {
            ProviderKind::Anthropic => (Some("https://api.anthropic.com"), None),
            ProviderKind::Zai => (
                Some("https://api.z.ai/api/anthropic"),
                Some("https://api.z.ai/api/paas/v4"),
            ),
            ProviderKind::DeepSeek => (None, Some("https://api.deepseek.com/v1")),
            ProviderKind::OpenAi => (None, Some("https://api.openai.com/v1")),
            ProviderKind::Codex => (None, Some("https://chatgpt.com/backend-api/codex")),
            ProviderKind::Minimax => (
                Some("https://api.minimaxi.com/anthropic"),
                Some("https://api.minimaxi.com/v1"),
            ),
            ProviderKind::Kimi => (
                Some("https://api.moonshot.ai/anthropic"),
                Some("https://api.moonshot.ai/v1"),
            ),
            ProviderKind::OpencodeGo => (
                Some("https://opencode.ai/zen/go"),
                Some("https://opencode.ai/zen/go/v1"),
            ),
            ProviderKind::Muse => (Some("https://api.meta.ai"), Some("https://api.meta.ai/v1")),
        }
    }
}

/// Cycle widget state for how far a provider participates. Mirrors
/// `hub::config::ProviderMode` — kept in sync manually, as `proxy-tui`
/// does not depend on the proxy crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderModeInput {
    #[default]
    Enabled,
    Monitor,
    Disabled,
}

impl ProviderModeInput {
    pub fn label(self) -> &'static str {
        match self {
            ProviderModeInput::Enabled => "enabled",
            ProviderModeInput::Monitor => "monitor",
            ProviderModeInput::Disabled => "disabled",
        }
    }

    /// Longer text for the form row, where the short label alone doesn't say
    /// what the middle state does.
    pub fn description(self) -> &'static str {
        match self {
            ProviderModeInput::Enabled => "serves requests",
            ProviderModeInput::Monitor => "usage only, never called",
            ProviderModeInput::Disabled => "off",
        }
    }

    /// Read the payload's `mode`, falling back to the legacy `enabled` flag
    /// when talking to a daemon that predates the field.
    pub fn from_payload(mode: Option<&str>, enabled: bool) -> Self {
        match mode {
            Some("monitor") => ProviderModeInput::Monitor,
            Some("disabled") => ProviderModeInput::Disabled,
            Some("enabled") => ProviderModeInput::Enabled,
            _ if enabled => ProviderModeInput::Enabled,
            _ => ProviderModeInput::Disabled,
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            ProviderModeInput::Enabled => ProviderModeInput::Monitor,
            ProviderModeInput::Monitor => ProviderModeInput::Disabled,
            ProviderModeInput::Disabled => ProviderModeInput::Enabled,
        }
    }

    pub fn cycle_prev(self) -> Self {
        match self {
            ProviderModeInput::Enabled => ProviderModeInput::Disabled,
            ProviderModeInput::Monitor => ProviderModeInput::Enabled,
            ProviderModeInput::Disabled => ProviderModeInput::Monitor,
        }
    }
}

/// Cycle widget state for MiniMax thinking_mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingModeInput {
    #[default]
    Unset,
    SplitOnly,
    StripAll,
}

impl ThinkingModeInput {
    pub fn label(self) -> &'static str {
        match self {
            ThinkingModeInput::Unset => "unset",
            ThinkingModeInput::SplitOnly => "split_only",
            ThinkingModeInput::StripAll => "strip_all",
        }
    }

    pub fn as_option(self) -> Option<&'static str> {
        match self {
            ThinkingModeInput::Unset => None,
            ThinkingModeInput::SplitOnly => Some("split_only"),
            ThinkingModeInput::StripAll => Some("strip_all"),
        }
    }

    pub fn from_option(opt: Option<&str>) -> Self {
        match opt {
            Some("split_only") => ThinkingModeInput::SplitOnly,
            Some("strip_all") => ThinkingModeInput::StripAll,
            _ => ThinkingModeInput::Unset,
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            ThinkingModeInput::Unset => ThinkingModeInput::SplitOnly,
            ThinkingModeInput::SplitOnly => ThinkingModeInput::StripAll,
            ThinkingModeInput::StripAll => ThinkingModeInput::Unset,
        }
    }

    pub fn cycle_prev(self) -> Self {
        match self {
            ThinkingModeInput::Unset => ThinkingModeInput::StripAll,
            ThinkingModeInput::SplitOnly => ThinkingModeInput::Unset,
            ThinkingModeInput::StripAll => ThinkingModeInput::SplitOnly,
        }
    }
}

/// Cycle widget state for the per-provider wire-format policy. Unlike the
/// other cycles there is no "unset": `both` is the default and is sent
/// explicitly, so an edit can always move a provider back off a pinned format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatModeInput {
    #[default]
    Both,
    Anthropic,
    OpenAi,
}

impl FormatModeInput {
    pub fn label(self) -> &'static str {
        match self {
            FormatModeInput::Both => "both",
            FormatModeInput::Anthropic => "anthropic only",
            FormatModeInput::OpenAi => "openai only",
        }
    }

    pub fn as_option(self) -> Option<&'static str> {
        match self {
            FormatModeInput::Both => Some("both"),
            FormatModeInput::Anthropic => Some("anthropic"),
            FormatModeInput::OpenAi => Some("openai"),
        }
    }

    pub fn from_option(opt: Option<&str>) -> Self {
        match opt {
            Some("anthropic") => FormatModeInput::Anthropic,
            Some("openai") => FormatModeInput::OpenAi,
            _ => FormatModeInput::Both,
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            FormatModeInput::Both => FormatModeInput::Anthropic,
            FormatModeInput::Anthropic => FormatModeInput::OpenAi,
            FormatModeInput::OpenAi => FormatModeInput::Both,
        }
    }

    pub fn cycle_prev(self) -> Self {
        match self {
            FormatModeInput::Both => FormatModeInput::OpenAi,
            FormatModeInput::Anthropic => FormatModeInput::Both,
            FormatModeInput::OpenAi => FormatModeInput::Anthropic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormField {
    Name,
    Kind,
    AnthropicBaseUrl,
    OpenaiBaseUrl,
    FormatMode,
    ThinkingMode,
    SanitizeEmptyTools,
    AuthKind,
    AuthValue,
    Mode,
    Save,
}

impl FormField {
    pub fn next(self, auth_kind: AuthInputKind, provider_kind: ProviderKind) -> Self {
        let order = field_order(auth_kind, provider_kind);
        let idx = order.iter().position(|f| *f == self).unwrap_or(0);
        order[(idx + 1) % order.len()]
    }
    pub fn prev(self, auth_kind: AuthInputKind, provider_kind: ProviderKind) -> Self {
        let order = field_order(auth_kind, provider_kind);
        let idx = order.iter().position(|f| *f == self).unwrap_or(0);
        order[(idx + order.len() - 1) % order.len()]
    }
}

/// Field traversal order. AuthValue is omitted when the auth kind doesn't
/// need a typed value.
fn field_order(auth_kind: AuthInputKind, provider_kind: ProviderKind) -> Vec<FormField> {
    let mut order = vec![
        FormField::Name,
        FormField::Kind,
        FormField::AnthropicBaseUrl,
        FormField::OpenaiBaseUrl,
    ];
    // Codex is bespoke (always the OpenAI Responses API), so a format policy
    // would be inert there.
    if provider_kind != ProviderKind::Codex {
        order.push(FormField::FormatMode);
    }
    if provider_kind == ProviderKind::Minimax {
        order.push(FormField::ThinkingMode);
    }
    if provider_kind == ProviderKind::Kimi {
        order.push(FormField::SanitizeEmptyTools);
    }
    order.push(FormField::AuthKind);
    if matches!(auth_kind, AuthInputKind::ApiKey | AuthInputKind::Bearer) {
        order.push(FormField::AuthValue);
    }
    order.push(FormField::Mode);
    order.push(FormField::Save);
    order
}

#[derive(Debug, Clone)]
pub enum FormMode {
    Add,
    Edit {
        original_index: usize,
        original_name: String,
    },
}

#[derive(Debug, Clone)]
pub enum FormState {
    Editing,
    Saving,
    OAuthAwaitingCode {
        authorization_url: String,
        state_id: String,
        code_input: String,
        /// Device-code flows (Muse) only: the code to enter on the page.
        user_code: Option<String>,
    },
    OAuthExchanging,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct ProviderFormModal {
    pub mode: FormMode,
    pub focused: FormField,
    pub name: String,
    pub kind: ProviderKind,
    pub anthropic_base_url: String,
    pub openai_base_url: String,
    pub format_mode: FormatModeInput,
    pub thinking_mode: ThinkingModeInput,
    pub sanitize_empty_tools: bool,
    /// How far this provider participates: serving, watched-only, or off.
    pub provider_mode: ProviderModeInput,
    pub auth_kind: AuthInputKind,
    pub auth_value: String,
    /// Preserved across edits (not yet editable in the form UI). Carries the
    /// provider's per-provider concurrency cap so a TUI edit doesn't reset it.
    pub max_concurrent: Option<usize>,
    pub state: FormState,
    /// Inline validation error rendered red at top of modal. Cleared on
    /// any field edit.
    pub error: Option<String>,
}

impl ProviderFormModal {
    pub fn new_for_add() -> Self {
        Self {
            mode: FormMode::Add,
            focused: FormField::Name,
            name: String::new(),
            kind: ProviderKind::Anthropic,
            anthropic_base_url: String::new(),
            openai_base_url: String::new(),
            format_mode: FormatModeInput::Both,
            thinking_mode: ThinkingModeInput::Unset,
            sanitize_empty_tools: false,
            provider_mode: ProviderModeInput::Enabled,
            auth_kind: AuthInputKind::ApiKey,
            auth_value: String::new(),
            max_concurrent: None,
            state: FormState::Editing,
            error: None,
        }
    }

    pub fn from_credential(index: usize, p: &CredentialPayload) -> Self {
        let auth_kind = AuthInputKind::from_payload(&p.auth);
        let auth_value = match &p.auth {
            AuthPayload::ApiKey { value } | AuthPayload::Bearer { value } => value.clone(),
            _ => String::new(),
        };
        Self {
            mode: FormMode::Edit {
                original_index: index,
                original_name: p.name.clone(),
            },
            focused: FormField::Name,
            name: p.name.clone(),
            kind: ProviderKind::from_str_or_default(&p.kind),
            anthropic_base_url: p.anthropic_base_url.clone().unwrap_or_default(),
            openai_base_url: p.openai_base_url.clone().unwrap_or_default(),
            format_mode: FormatModeInput::from_option(p.format_mode.as_deref()),
            thinking_mode: ThinkingModeInput::from_option(p.thinking_mode.as_deref()),
            sanitize_empty_tools: p.sanitize_empty_tools.unwrap_or(false),
            provider_mode: ProviderModeInput::from_payload(p.mode.as_deref(), p.enabled),
            auth_kind,
            auth_value,
            max_concurrent: p.max_concurrent,
            state: FormState::Editing,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeleteConfirmModal {
    pub credential_index: usize,
    pub credential_name: String,
    /// Model entries and quota rules naming the credential. Non-empty means
    /// delete is blocked; the UI must not offer `[y]` in that case.
    pub blocking_refs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaField {
    Provider,
    Window,
    MaxRequests,
    MaxInputTokens,
    MaxOutputTokens,
    WarnPct,
    Save,
}

impl QuotaField {
    pub fn next(self) -> Self {
        match self {
            Self::Provider => Self::Window,
            Self::Window => Self::MaxRequests,
            Self::MaxRequests => Self::MaxInputTokens,
            Self::MaxInputTokens => Self::MaxOutputTokens,
            Self::MaxOutputTokens => Self::WarnPct,
            Self::WarnPct => Self::Save,
            Self::Save => Self::Provider,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Provider => Self::Save,
            Self::Window => Self::Provider,
            Self::MaxRequests => Self::Window,
            Self::MaxInputTokens => Self::MaxRequests,
            Self::MaxOutputTokens => Self::MaxInputTokens,
            Self::WarnPct => Self::MaxOutputTokens,
            Self::Save => Self::WarnPct,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuotaFormModal {
    pub mode: FormMode,
    pub focused: QuotaField,
    pub provider: String,
    pub window: String,
    pub max_requests: String,
    pub max_input_tokens: String,
    pub max_output_tokens: String,
    pub warn_pct: String,
    pub error: Option<String>,
}

impl QuotaFormModal {
    pub fn new_for_add() -> Self {
        Self {
            mode: FormMode::Add,
            focused: QuotaField::Provider,
            provider: String::new(),
            window: String::new(),
            max_requests: String::new(),
            max_input_tokens: String::new(),
            max_output_tokens: String::new(),
            warn_pct: "80".into(),
            error: None,
        }
    }

    pub fn from_rule(index: usize, quota: &hub_api::QuotaPayload) -> Self {
        Self {
            mode: FormMode::Edit {
                original_index: index,
                original_name: quota.provider.clone(),
            },
            focused: QuotaField::Provider,
            provider: quota.provider.clone(),
            window: quota.window.clone(),
            max_requests: quota
                .max_requests
                .map(|v| v.to_string())
                .unwrap_or_default(),
            max_input_tokens: quota
                .max_input_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
            max_output_tokens: quota
                .max_output_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
            warn_pct: quota.warn_pct.to_string(),
            error: None,
        }
    }
}

pub struct AppState {
    pub mode: AppMode,
    pub login: LoginForm,
    /// Where the signed-in session is kept between runs.
    pub session_path: std::path::PathBuf,
    pub view: View,
    pub modal: Modal,
    pub status: Option<Result<StatusResponse, String>>,
    pub config: Option<Result<ConfigPayload, String>>,
    pub quota: Option<Result<QuotaStatusListDto, String>>,
    pub config_section: ConfigSection,
    pub credentials_selected: usize,
    pub models_selected: usize,
    pub quota_selected: usize,
    pub requests: RequestsPaneState,
    pub usage: UsagePaneState,
    pub account: AccountPaneState,
    /// Background-thread channel for in-flight Account fetches.
    /// `None` = no fetch in progress; `Some(rx)` = waiting on a result.
    pub account_rx:
        Option<std::sync::mpsc::Receiver<Result<hub_api::AccountUsageResponse, String>>>,
    pub flash: Option<String>,
    pub should_quit: bool,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            mode: AppMode::ProxyRequired,
            login: LoginForm::new(String::new()),
            session_path: crate::session::path(),
            view: View::Status,
            modal: Modal::None,
            status: None,
            config: None,
            quota: None,
            config_section: ConfigSection::Credentials,
            credentials_selected: 0,
            models_selected: 0,
            quota_selected: 0,
            requests: RequestsPaneState::default(),
            usage: UsagePaneState::default(),
            account: AccountPaneState::default(),
            account_rx: None,
            flash: None,
            should_quit: false,
        }
    }

    pub fn set_view(&mut self, v: View) {
        self.view = v;
    }

    pub fn set_status(&mut self, r: Result<StatusResponse, String>) {
        self.status = Some(r);
    }

    pub fn set_config(&mut self, r: Result<ConfigPayload, String>) {
        if let Ok(cfg) = &r {
            // Clamp selections if a list shrank.
            if self.credentials_selected >= cfg.credentials.len() {
                self.credentials_selected = cfg.credentials.len().saturating_sub(1);
            }
            if self.models_selected >= cfg.models.len() {
                self.models_selected = cfg.models.len().saturating_sub(1);
            }
        }
        self.config = Some(r);
    }

    pub fn set_recent(&mut self, r: Result<RecentRequestsResponse, String>) {
        match r {
            Ok(resp) => {
                self.requests.items = resp.items;
                self.requests.total_count = resp.total_count;
                self.requests.fetched_offset = self.requests.items.len();
                if self.requests.selected >= self.requests.items.len() {
                    self.requests.selected = self.requests.items.len().saturating_sub(1);
                }
                self.requests.last_error = None;
                self.requests.loading = false;
            }
            Err(e) => {
                self.requests.last_error = Some(e);
                self.requests.loading = false;
            }
        }
    }

    pub fn flash(&mut self, msg: impl Into<String>) {
        self.flash = Some(msg.into());
    }

    pub fn selected_credential(&self) -> Option<&CredentialPayload> {
        let cfg = self.config.as_ref().and_then(|r| r.as_ref().ok())?;
        cfg.credentials.get(self.credentials_selected)
    }

    pub fn move_selection_down(&mut self) {
        match self.view {
            View::Config => match self.config_section {
                ConfigSection::Credentials => {
                    if let Some(Ok(cfg)) = &self.config
                        && self.credentials_selected + 1 < cfg.credentials.len()
                    {
                        self.credentials_selected += 1;
                    }
                }
                ConfigSection::Models => {
                    if let Some(Ok(cfg)) = &self.config
                        && self.models_selected + 1 < cfg.models.len()
                    {
                        self.models_selected += 1;
                    }
                }
                ConfigSection::Quotas => {
                    if let Some(Ok(cfg)) = &self.config
                        && self.quota_selected + 1 < cfg.quota.len()
                    {
                        self.quota_selected += 1;
                    }
                }
                ConfigSection::Settings => {}
            },
            View::Requests if self.requests.selected + 1 < self.requests.items.len() => {
                self.requests.selected += 1;
            }
            _ => {}
        }
    }

    pub fn move_selection_up(&mut self) {
        match self.view {
            View::Config => match self.config_section {
                ConfigSection::Credentials => {
                    self.credentials_selected = self.credentials_selected.saturating_sub(1);
                }
                ConfigSection::Models => {
                    self.models_selected = self.models_selected.saturating_sub(1);
                }
                ConfigSection::Quotas => {
                    self.quota_selected = self.quota_selected.saturating_sub(1);
                }
                ConfigSection::Settings => {}
            },
            View::Requests => {
                self.requests.selected = self.requests.selected.saturating_sub(1);
            }
            _ => {}
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod form_field_tests {
    use super::*;

    #[test]
    fn next_wraps_past_save_back_to_name() {
        let f = FormField::Save;
        assert_eq!(
            f.next(AuthInputKind::ApiKey, ProviderKind::Anthropic),
            FormField::Name
        );
    }

    #[test]
    fn prev_wraps_from_name_to_save() {
        let f = FormField::Name;
        assert_eq!(
            f.prev(AuthInputKind::ApiKey, ProviderKind::Anthropic),
            FormField::Save
        );
    }

    #[test]
    fn browser_login_skips_auth_value_field() {
        let f = FormField::AuthKind;
        assert_eq!(
            f.next(AuthInputKind::OAuthAnthropic, ProviderKind::Anthropic),
            FormField::Mode
        );
    }

    #[test]
    fn provider_mode_cycles_through_all_three_states() {
        let m = ProviderModeInput::Enabled;
        assert_eq!(m.cycle_next(), ProviderModeInput::Monitor);
        assert_eq!(m.cycle_next().cycle_next(), ProviderModeInput::Disabled);
        assert_eq!(m.cycle_next().cycle_next().cycle_next(), m);
        assert_eq!(m.cycle_prev(), ProviderModeInput::Disabled);
    }

    #[test]
    fn provider_mode_falls_back_to_the_legacy_enabled_flag() {
        assert_eq!(
            ProviderModeInput::from_payload(None, false),
            ProviderModeInput::Disabled
        );
        assert_eq!(
            ProviderModeInput::from_payload(None, true),
            ProviderModeInput::Enabled
        );
        assert_eq!(
            ProviderModeInput::from_payload(Some("monitor"), true),
            ProviderModeInput::Monitor,
            "an explicit mode wins over the legacy flag"
        );
    }

    #[test]
    fn field_order_includes_mode() {
        let order = field_order(AuthInputKind::ApiKey, ProviderKind::Anthropic);
        assert!(order.contains(&FormField::Mode));
        assert_eq!(order.last().copied(), Some(FormField::Save));
    }

    #[test]
    fn api_key_includes_auth_value_field() {
        let f = FormField::AuthKind;
        assert_eq!(
            f.next(AuthInputKind::ApiKey, ProviderKind::Anthropic),
            FormField::AuthValue
        );
    }

    #[test]
    fn format_mode_field_offered_for_upstream_kinds_and_hidden_for_codex() {
        let f = FormField::OpenaiBaseUrl;
        assert_eq!(
            f.next(AuthInputKind::ApiKey, ProviderKind::Minimax),
            FormField::FormatMode
        );
        assert_eq!(
            f.next(AuthInputKind::ApiKey, ProviderKind::Codex),
            FormField::AuthKind
        );
    }

    #[test]
    fn format_mode_input_cycles_through_all_three() {
        use super::FormatModeInput;
        assert_eq!(
            FormatModeInput::Both.cycle_next(),
            FormatModeInput::Anthropic
        );
        assert_eq!(
            FormatModeInput::Anthropic.cycle_next(),
            FormatModeInput::OpenAi
        );
        assert_eq!(FormatModeInput::OpenAi.cycle_next(), FormatModeInput::Both);
        assert_eq!(FormatModeInput::Both.cycle_prev(), FormatModeInput::OpenAi);
    }

    #[test]
    fn format_mode_input_round_trips_through_payload_strings() {
        use super::FormatModeInput;
        for m in [
            FormatModeInput::Both,
            FormatModeInput::Anthropic,
            FormatModeInput::OpenAi,
        ] {
            assert_eq!(FormatModeInput::from_option(m.as_option()), m);
        }
        assert_eq!(FormatModeInput::from_option(None), FormatModeInput::Both);
    }

    #[test]
    fn thinking_mode_input_cycle() {
        use super::ThinkingModeInput;
        assert_eq!(
            ThinkingModeInput::Unset.cycle_next(),
            ThinkingModeInput::SplitOnly
        );
        assert_eq!(
            ThinkingModeInput::SplitOnly.cycle_next(),
            ThinkingModeInput::StripAll
        );
        assert_eq!(
            ThinkingModeInput::StripAll.cycle_next(),
            ThinkingModeInput::Unset
        );
        assert_eq!(
            ThinkingModeInput::Unset.cycle_prev(),
            ThinkingModeInput::StripAll
        );
    }

    #[test]
    fn thinking_mode_input_from_option() {
        use super::ThinkingModeInput;
        assert_eq!(
            ThinkingModeInput::from_option(Some("split_only")),
            ThinkingModeInput::SplitOnly
        );
        assert_eq!(
            ThinkingModeInput::from_option(Some("strip_all")),
            ThinkingModeInput::StripAll
        );
        assert_eq!(
            ThinkingModeInput::from_option(None),
            ThinkingModeInput::Unset
        );
        assert_eq!(
            ThinkingModeInput::from_option(Some("garbage")),
            ThinkingModeInput::Unset
        );
    }

    #[test]
    fn minimax_includes_thinking_mode_field() {
        use super::{AuthInputKind, FormField, ProviderKind, field_order};
        let order = field_order(AuthInputKind::ApiKey, ProviderKind::Minimax);
        assert!(order.contains(&FormField::ThinkingMode));
    }

    #[test]
    fn quota_field_navigation_includes_save() {
        assert_eq!(QuotaField::WarnPct.next(), QuotaField::Save);
        assert_eq!(QuotaField::Save.next(), QuotaField::Provider);
        assert_eq!(QuotaField::Provider.prev(), QuotaField::Save);
        assert_eq!(QuotaField::Save.prev(), QuotaField::WarnPct);
    }

    #[test]
    fn provider_kind_cycle() {
        // next direction
        assert_eq!(ProviderKind::Anthropic.cycle_next(), ProviderKind::Zai);
        assert_eq!(ProviderKind::Zai.cycle_next(), ProviderKind::DeepSeek);
        assert_eq!(ProviderKind::DeepSeek.cycle_next(), ProviderKind::OpenAi);
        assert_eq!(ProviderKind::OpenAi.cycle_next(), ProviderKind::Codex);
        assert_eq!(ProviderKind::Codex.cycle_next(), ProviderKind::Minimax);
        assert_eq!(ProviderKind::Minimax.cycle_next(), ProviderKind::Kimi);
        assert_eq!(ProviderKind::Kimi.cycle_next(), ProviderKind::OpencodeGo);
        assert_eq!(ProviderKind::OpencodeGo.cycle_next(), ProviderKind::Muse);
        assert_eq!(ProviderKind::Muse.cycle_next(), ProviderKind::Anthropic);
        // prev direction
        assert_eq!(ProviderKind::Anthropic.cycle_prev(), ProviderKind::Muse);
        assert_eq!(ProviderKind::Muse.cycle_prev(), ProviderKind::OpencodeGo);
        assert_eq!(ProviderKind::OpencodeGo.cycle_prev(), ProviderKind::Kimi);
        assert_eq!(ProviderKind::Kimi.cycle_prev(), ProviderKind::Minimax);
        assert_eq!(ProviderKind::Minimax.cycle_prev(), ProviderKind::Codex);
        assert_eq!(ProviderKind::Codex.cycle_prev(), ProviderKind::OpenAi);
        assert_eq!(ProviderKind::OpenAi.cycle_prev(), ProviderKind::DeepSeek);
        assert_eq!(ProviderKind::DeepSeek.cycle_prev(), ProviderKind::Zai);
        assert_eq!(ProviderKind::Zai.cycle_prev(), ProviderKind::Anthropic);
    }

    #[test]
    fn auth_kind_cycles_both_ways_through_every_kind() {
        let mut k = AuthInputKind::ApiKey;
        let mut seen = vec![];
        for _ in 0..5 {
            seen.push(k);
            assert_eq!(k.cycle().cycle_back(), k);
            k = k.cycle();
        }
        assert_eq!(k, AuthInputKind::ApiKey);
        assert!(seen.contains(&AuthInputKind::LoginMuse));
        assert!(AuthInputKind::LoginMuse.is_browser_login());
        assert!(!AuthInputKind::Bearer.is_browser_login());
    }

    #[test]
    fn muse_kind_prefills_meta_urls() {
        assert_eq!(
            ProviderKind::from_str_or_default("muse"),
            ProviderKind::Muse
        );
        assert_eq!(
            ProviderKind::Muse.default_urls(),
            (Some("https://api.meta.ai"), Some("https://api.meta.ai/v1"))
        );
    }

    #[test]
    fn kimi_includes_sanitize_empty_tools_field() {
        use super::{AuthInputKind, FormField, ProviderKind, field_order};
        let order = field_order(AuthInputKind::ApiKey, ProviderKind::Kimi);
        assert!(order.contains(&FormField::SanitizeEmptyTools));
    }

    #[test]
    fn non_kimi_excludes_sanitize_empty_tools_field() {
        use super::{AuthInputKind, FormField, ProviderKind, field_order};
        let order = field_order(AuthInputKind::ApiKey, ProviderKind::Zai);
        assert!(!order.contains(&FormField::SanitizeEmptyTools));
    }

    #[test]
    fn cycle_includes_kimi() {
        assert_eq!(ProviderKind::Minimax.cycle_next(), ProviderKind::Kimi);
        assert_eq!(ProviderKind::Kimi.cycle_next(), ProviderKind::OpencodeGo);
        assert_eq!(ProviderKind::OpencodeGo.cycle_prev(), ProviderKind::Kimi);
        assert_eq!(ProviderKind::Kimi.cycle_prev(), ProviderKind::Minimax);
        assert_eq!(
            ProviderKind::from_str_or_default("kimi"),
            ProviderKind::Kimi
        );
        assert_eq!(ProviderKind::Kimi.label(), "kimi");
    }

    #[test]
    fn cycle_includes_opencode_go() {
        assert_eq!(ProviderKind::Kimi.cycle_next(), ProviderKind::OpencodeGo);
        assert_eq!(ProviderKind::OpencodeGo.cycle_next(), ProviderKind::Muse);
        assert_eq!(ProviderKind::Muse.cycle_prev(), ProviderKind::OpencodeGo);
        assert_eq!(ProviderKind::OpencodeGo.cycle_prev(), ProviderKind::Kimi);
        assert_eq!(
            ProviderKind::from_str_or_default("opencode_go"),
            ProviderKind::OpencodeGo
        );
        assert_eq!(
            ProviderKind::from_str_or_default("opencode-go"),
            ProviderKind::OpencodeGo
        );
        assert_eq!(ProviderKind::OpencodeGo.label(), "opencode_go");
        assert_eq!(
            ProviderKind::OpencodeGo.default_urls(),
            (
                Some("https://opencode.ai/zen/go"),
                Some("https://opencode.ai/zen/go/v1")
            )
        );
    }
}

#[cfg(test)]
mod range_preset_tests {
    use super::*;

    #[test]
    fn today_uses_local_midnight_to_now() {
        let now = 1_730_086_400_000;
        let midnight = 1_730_073_600_000;
        assert_eq!(RangePreset::Today.to_range(now, midnight), (midnight, now));
    }

    #[test]
    fn d7_subtracts_seven_days() {
        let now = 1_730_086_400_000;
        let (from, to) = RangePreset::D7.to_range(now, 0);
        assert_eq!(to, now);
        assert_eq!(now - from, 7 * 86_400_000);
    }

    #[test]
    fn all_starts_at_epoch() {
        let now = 1_730_086_400_000;
        assert_eq!(RangePreset::All.to_range(now, 0), (0, now));
    }
}
