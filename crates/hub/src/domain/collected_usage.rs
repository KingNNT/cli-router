//! Usage rows a local collector pushes (OpenCode, Claude Code, Codex), and
//! their summaries.

/// The local tool a collected row was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UsageSourceKind {
    OpenCode,
    ClaudeCode,
    Codex,
}

impl UsageSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "opencode" => Some(Self::OpenCode),
            "claude_code" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

/// One assistant message's usage. Identity: `(machine_name, source,
/// source_message_id)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectedRow {
    pub machine_name: String,
    pub source: UsageSourceKind,
    pub source_message_id: String,
    pub session_id: String,
    pub project: String,
    pub model: String,
    pub provider: String,
    pub occurred_at_ms: i64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Cost the source tool recorded, if any.
    pub source_cost_usd: Option<f64>,
    /// Cost from the server's pricing table, if the model has an entry.
    pub cost_usd: Option<f64>,
}

impl CollectedRow {
    /// The cost a summary counts: server price, else the source's, else 0.
    pub fn effective_cost(&self) -> f64 {
        self.cost_usd.or(self.source_cost_usd).unwrap_or(0.0)
    }
}

/// Sums for one group: a day (`YYYY-MM-DD`), a model, or `machine/source`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollectedTotal {
    pub key: String,
    pub messages: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: f64,
}

impl CollectedTotal {
    pub fn new(key: String) -> Self {
        Self {
            key,
            ..Self::default()
        }
    }

    pub fn add(&mut self, r: &CollectedRow) {
        self.messages += 1;
        self.input_tokens += r.input_tokens;
        self.output_tokens += r.output_tokens;
        self.reasoning_tokens += r.reasoning_tokens;
        self.cache_read_tokens += r.cache_read_tokens;
        self.cache_write_tokens += r.cache_write_tokens;
        self.cost_usd += r.effective_cost();
    }

    /// Adds another group's sums (its key is ignored).
    pub fn merge(&mut self, o: &CollectedTotal) {
        self.messages += o.messages;
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.reasoning_tokens += o.reasoning_tokens;
        self.cache_read_tokens += o.cache_read_tokens;
        self.cache_write_tokens += o.cache_write_tokens;
        self.cost_usd += o.cost_usd;
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollectedSummary {
    pub from_ms: i64,
    pub to_ms: i64,
    /// Ascending by date.
    pub daily: Vec<CollectedTotal>,
    /// Descending by cost.
    pub models: Vec<CollectedTotal>,
    /// Descending by cost; key `machine/source`.
    pub machines: Vec<CollectedTotal>,
}
