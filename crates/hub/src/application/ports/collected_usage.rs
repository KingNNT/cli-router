//! Storage for usage rows pushed by local collectors.

use async_trait::async_trait;

use crate::application::errors::ProxyError;
use crate::domain::collected_usage::{CollectedRow, CollectedSummary};

#[async_trait]
pub trait CollectedUsagePort: Send + Sync {
    /// Insert or replace each row by `(machine_name, source,
    /// source_message_id)`, owned by `user_id`. Returns the rows written.
    async fn upsert(
        &self,
        user_id: Option<i64>,
        rows: &[CollectedRow],
    ) -> Result<usize, ProxyError>;

    /// Totals for rows with `from_ms <= occurred_at <= to_ms`; `user_id`
    /// `None` means every user's rows.
    async fn summarize(
        &self,
        from_ms: i64,
        to_ms: i64,
        user_id: Option<i64>,
    ) -> Result<CollectedSummary, ProxyError>;
}
