use shared::application::errors::ApplicationError;

use crate::application::dto::CollectedRow;

/// The hub's `POST /v1/usage/ingest`.
pub trait IngestPort: Send + Sync {
    /// Sends one batch; returns the rows the hub stored.
    fn send(&self, machine_name: &str, rows: &[CollectedRow]) -> Result<usize, ApplicationError>;
}
