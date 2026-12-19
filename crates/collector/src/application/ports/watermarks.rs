use shared::application::errors::ApplicationError;

use crate::application::dto::SourceKind;

/// Per-source watermark: the newest `occurred_at_ms` the hub acknowledged.
pub trait WatermarkStore {
    /// 0 when the source was never synced.
    fn get(&self, kind: SourceKind) -> i64;

    /// Records and persists the watermark.
    fn set(&mut self, kind: SourceKind, ms: i64) -> Result<(), ApplicationError>;
}
