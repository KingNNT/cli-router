//! Non-blocking `RequestLogPort` that moves all request-log writes off the
//! request hot path.
//!
//! The previous design called `rusqlite` directly inside the async request
//! handler behind a shared `Mutex<Connection>` — so every request serialized
//! on one lock and paid an `INSERT`/`UPDATE` *before* the upstream call could
//! even start (`insert_started`) and again on completion. Under concurrency
//! that lock is the proxy's single biggest serialization point.
//!
//! `AsyncRequestLog` replaces that with a bounded channel: the hot-path
//! methods only `try_send` a command (no lock, no DB I/O) and a single drain
//! task owns the underlying writer and applies the writes serially. Ordering
//! is preserved because the channel is FIFO and there is exactly one consumer,
//! so a `complete`/`fail` is always applied after its `insert_started`.
//!
//! Logging is best-effort: if the queue is full the event is dropped with a
//! warning rather than blocking or failing the request. A dropped `started`
//! simply means the later `complete` updates no row — the request still
//! succeeds.

use crate::application::errors::ProxyError;
use crate::application::ports::{RequestLogPort, RequestLogWriter};
use crate::domain::{RequestStart, RequestUsage};
use std::sync::Arc;
use tokio::sync::mpsc;

/// One queued request-log mutation.
#[derive(Debug)]
pub enum LogCommand {
    Started(RequestStart),
    Complete {
        id: String,
        finished_at: i64,
        usage: RequestUsage,
    },
    Fail {
        id: String,
        finished_at: i64,
        error_message: String,
        usage: RequestUsage,
    },
}

/// Channel-backed `RequestLogPort`. Cheap to clone-wrap in an `Arc`.
pub struct AsyncRequestLog {
    tx: mpsc::Sender<LogCommand>,
}

impl AsyncRequestLog {
    /// Build the wrapper and hand back the receiver without spawning a drain
    /// task. Used by tests to drive draining deterministically.
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<LogCommand>) {
        let (tx, rx) = mpsc::channel(capacity);
        (Self { tx }, rx)
    }

    /// Build the wrapper and spawn the drain task that applies queued writes to
    /// `writer` until the channel closes (all senders dropped).
    pub fn spawn(writer: Arc<dyn RequestLogWriter>, capacity: usize) -> Self {
        let (me, rx) = Self::new(capacity);
        tokio::spawn(run_drain(rx, writer));
        me
    }

    fn enqueue(&self, cmd: LogCommand) {
        if let Err(e) = self.tx.try_send(cmd) {
            // Full or closed: drop the event. Never block or fail the request.
            tracing::warn!(error = %e, "request-log queue unavailable; dropping log event");
        }
    }
}

/// Drain loop: apply each queued command to the writer. Errors are logged but
/// never propagated — the client has already been served.
pub async fn run_drain(mut rx: mpsc::Receiver<LogCommand>, writer: Arc<dyn RequestLogWriter>) {
    while let Some(cmd) = rx.recv().await {
        let result = match cmd {
            LogCommand::Started(start) => writer.insert_started(&start).await,
            LogCommand::Complete {
                id,
                finished_at,
                usage,
            } => writer.complete(&id, finished_at, &usage).await,
            LogCommand::Fail {
                id,
                finished_at,
                error_message,
                usage,
            } => writer.fail(&id, finished_at, &error_message, &usage).await,
        };
        if let Err(e) = result {
            tracing::error!(error = %e, "failed to persist queued request-log event");
        }
    }
}

impl RequestLogPort for AsyncRequestLog {
    fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
        self.enqueue(LogCommand::Started(start.clone()));
        Ok(())
    }

    fn complete(&self, id: &str, finished_at: i64, usage: &RequestUsage) -> Result<(), ProxyError> {
        self.enqueue(LogCommand::Complete {
            id: id.to_string(),
            finished_at,
            usage: usage.clone(),
        });
        Ok(())
    }

    fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        self.enqueue(LogCommand::Fail {
            id: id.to_string(),
            finished_at,
            error_message: error_message.to_string(),
            usage: usage.clone(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::storage::memory::InMemoryRequestLog;
    use crate::application::ports::RequestLogReadPort;

    fn start(id: &str) -> RequestStart {
        RequestStart {
            id: id.to_string(),
            user_id: None,
            provider: "anthropic".into(),
            model: "claude-x".into(),
            started_at: 1_000,
        }
    }

    #[tokio::test]
    async fn drains_started_then_complete_to_underlying_writer() {
        let store = Arc::new(InMemoryRequestLog::new());
        let (log, rx) = AsyncRequestLog::new(100);

        log.insert_started(&start("req-1")).unwrap();
        let usage = RequestUsage {
            output_tokens: Some(42),
            ..Default::default()
        };
        log.complete("req-1", 2_000, &usage).unwrap();

        drop(log); // close the channel so the drain loop terminates
        run_drain(rx, store.clone()).await;

        let by_status = store.count_by_status().await.unwrap();
        assert_eq!(by_status.get("completed").copied(), Some(1));
    }

    #[tokio::test]
    async fn full_queue_drops_event_without_error() {
        // Capacity 1, no drain task: the second send finds the queue full.
        let (log, _rx) = AsyncRequestLog::new(1);

        assert!(log.insert_started(&start("a")).is_ok()); // queued
        assert!(log.insert_started(&start("b")).is_ok()); // dropped, still Ok
    }
}
