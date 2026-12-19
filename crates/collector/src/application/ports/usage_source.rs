use shared::application::errors::ApplicationError;

use crate::application::dto::{CollectedRow, SourceKind};

/// A local tool's usage, read-only.
pub trait UsageSource: Send + Sync {
    fn kind(&self) -> SourceKind;

    /// Rows with `occurred_at_ms >= since_ms`, oldest first (ties by id).
    fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError>;
}

/// The order `rows_since` promises: oldest first, ties by message id.
pub fn sort_rows(rows: &mut [CollectedRow]) {
    rows.sort_by(|a, b| {
        a.occurred_at_ms
            .cmp(&b.occurred_at_ms)
            .then_with(|| a.source_message_id.cmp(&b.source_message_id))
    });
}
