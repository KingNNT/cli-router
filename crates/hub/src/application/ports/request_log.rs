//! Request-log ports.
//!
//! [`RequestLogPort`] is the hot-path sink: synchronous and fire-and-forget,
//! because it is also called when a response stream finishes, where nothing
//! can be awaited. The production implementation only enqueues.
//! [`RequestLogWriter`] is the storage side that the queue drains into.

use crate::application::errors::ProxyError;
use crate::domain::{RequestStart, RequestUsage};
use async_trait::async_trait;

pub trait RequestLogPort: Send + Sync {
    fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError>;
    fn complete(&self, id: &str, finished_at: i64, usage: &RequestUsage) -> Result<(), ProxyError>;
    fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError>;
}

/// Storage for request-log rows.
#[async_trait]
pub trait RequestLogWriter: Send + Sync {
    async fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError>;
    async fn complete(
        &self,
        id: &str,
        finished_at: i64,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError>;
    async fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError>;

    /// Mark all rows still in `status = 'started'` that are older than
    /// `cutoff_ms` (epoch millis) as `errored` with a timed-out message.
    /// Returns the number of rows swept.
    async fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError>;
}
