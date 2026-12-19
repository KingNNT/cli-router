//! One assistant message's usage, as a local tool recorded it.

use chrono::NaiveDate;
use shared::domain::value_objects::{ModelId, TokenBreakdown};

/// The local tool a row was read from. `as_str` is the hub's wire value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceKind {
    OpenCode,
    ClaudeCode,
    Codex,
}

impl SourceKind {
    pub const ALL: [SourceKind; 3] = [Self::OpenCode, Self::ClaudeCode, Self::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
        }
    }
}

/// Identity on the hub: `(machine_name, source, source_message_id)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectedRow {
    pub source: SourceKind,
    pub source_message_id: String,
    pub session_id: String,
    /// Working directory of the session; empty when the source has none.
    pub project: String,
    pub model: ModelId,
    pub provider: String,
    pub occurred_at_ms: i64,
    pub tokens: TokenBreakdown,
    /// Cost the tool itself recorded (OpenCode only).
    pub source_cost_usd: Option<f64>,
}

impl CollectedRow {
    /// UTC calendar date of `occurred_at_ms`.
    pub fn date(&self) -> NaiveDate {
        chrono::DateTime::from_timestamp_millis(self.occurred_at_ms)
            .map(|t| t.date_naive())
            .unwrap_or_default()
    }
}
