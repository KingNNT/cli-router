//! Request-log domain types.

#[derive(Debug, Clone)]
pub struct RequestStart {
    pub id: String, // uuid v4
    /// The user the request is billed to.
    pub user_id: Option<i64>,
    /// The virtual key the request came with.
    pub api_key_id: Option<i64>,
    pub provider: String, // 'anthropic'
    pub model: String,
    pub started_at: i64, // epoch ms
}

/// Which requests a read covers. `None` means no filter on that column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestScope {
    pub user_id: Option<i64>,
    pub api_key_id: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct RequestUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    /// e.g. "anthropic→openai" or "openai→anthropic"; None when passthrough.
    pub translation_direction: Option<String>,
    /// Config name of the provider that served the request. `None` keeps the
    /// value recorded when the request started.
    pub provider: Option<String>,
    /// Model actually sent upstream (differs from the requested model for
    /// aliases and `provider/model` namespaces).
    pub upstream_model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    Started,
    Completed,
    Errored,
}

impl RequestStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            RequestStatus::Started => "started",
            RequestStatus::Completed => "completed",
            RequestStatus::Errored => "errored",
        }
    }
}

/// Snapshot of a row in the `requests` table — what the read port returns.
#[derive(Debug, Clone)]
pub struct RequestRow {
    pub id: String,
    pub user_id: Option<i64>,
    pub api_key_id: Option<i64>,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub provider: String,
    pub model: String,
    pub status: String,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_creation_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub error_message: Option<String>,
    pub translation_direction: Option<String>,
    pub upstream_model: Option<String>,
}
