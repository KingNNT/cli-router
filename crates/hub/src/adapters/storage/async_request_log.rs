//! Non-blocking `RequestLogPort` that moves all request-log writes off the
//! request hot path.
//!
//! Writing to the database inside the request handler would make every
//! request pay an `INSERT`/`UPDATE` *before* the upstream call could even
//! start (`insert_started`) and again on completion.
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
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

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
    /// `writer`. The returned [`LogDrain`] finishes it on shutdown: senders
    /// live in shared state until the process exits, so the channel never
    /// closes by itself.
    pub fn spawn(writer: Arc<dyn RequestLogWriter>, capacity: usize) -> (Self, LogDrain) {
        let (me, rx) = Self::new(capacity);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(run_drain_until(rx, writer, stopped));
        (me, LogDrain { stop, task })
    }

    fn enqueue(&self, cmd: LogCommand) {
        if let Err(e) = self.tx.try_send(cmd) {
            // Full or closed: drop the event. Never block or fail the request.
            tracing::warn!(error = %e, "request-log queue unavailable; dropping log event");
        }
    }
}

/// Handle to the spawned drain task.
pub struct LogDrain {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl LogDrain {
    /// Stop accepting events, apply the ones already queued, and wait at most
    /// `timeout` for that. Returns `false` when the timeout ran out first.
    pub async fn shutdown(self, timeout: Duration) -> bool {
        let _ = self.stop.send(());
        tokio::time::timeout(timeout, self.task).await.is_ok()
    }
}

/// Like [`run_drain`], until `stop` fires: then close the queue (later sends
/// are dropped) and apply what is already in it.
async fn run_drain_until(
    mut rx: mpsc::Receiver<LogCommand>,
    writer: Arc<dyn RequestLogWriter>,
    mut stop: oneshot::Receiver<()>,
) {
    loop {
        tokio::select! {
            biased;
            cmd = rx.recv() => match cmd {
                Some(cmd) => apply(&*writer, cmd).await,
                None => return,
            },
            _ = &mut stop => break,
        }
    }
    rx.close();
    while let Some(cmd) = rx.recv().await {
        apply(&*writer, cmd).await;
    }
}

/// Drain loop: apply each queued command to the writer. Errors are logged but
/// never propagated — the client has already been served.
pub async fn run_drain(mut rx: mpsc::Receiver<LogCommand>, writer: Arc<dyn RequestLogWriter>) {
    while let Some(cmd) = rx.recv().await {
        apply(&*writer, cmd).await;
    }
}

async fn apply(writer: &dyn RequestLogWriter, cmd: LogCommand) {
    {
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
            api_key_id: None,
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

    /// A writer that takes a while per event, like a remote Postgres.
    struct SlowWriter(Arc<InMemoryRequestLog>);

    #[async_trait::async_trait]
    impl RequestLogWriter for SlowWriter {
        async fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            RequestLogWriter::insert_started(&*self.0, start).await
        }
        async fn complete(
            &self,
            id: &str,
            finished_at: i64,
            usage: &RequestUsage,
        ) -> Result<(), ProxyError> {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            RequestLogWriter::complete(&*self.0, id, finished_at, usage).await
        }
        async fn fail(
            &self,
            id: &str,
            finished_at: i64,
            error_message: &str,
            usage: &RequestUsage,
        ) -> Result<(), ProxyError> {
            RequestLogWriter::fail(&*self.0, id, finished_at, error_message, usage).await
        }
        async fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError> {
            RequestLogWriter::sweep_stale(&*self.0, cutoff_ms).await
        }
    }

    #[tokio::test]
    async fn shutdown_applies_events_still_queued() {
        // Senders stay alive (they live in shared state until the process
        // exits), so the drain must be told to finish, not wait for close.
        let store = Arc::new(InMemoryRequestLog::new());
        let (log, drain) = AsyncRequestLog::spawn(Arc::new(SlowWriter(store.clone())), 100);
        for i in 0..5 {
            let id = format!("req-{i}");
            log.insert_started(&start(&id)).unwrap();
            log.complete(&id, 2_000, &RequestUsage::default()).unwrap();
        }

        assert!(drain.shutdown(std::time::Duration::from_secs(5)).await);

        let by_status = store.count_by_status().await.unwrap();
        assert_eq!(by_status.get("completed").copied(), Some(5));
        // Events after shutdown are dropped, not queued forever.
        assert!(log.insert_started(&start("late")).is_ok());
    }

    #[tokio::test]
    async fn full_queue_drops_event_without_error() {
        // Capacity 1, no drain task: the second send finds the queue full.
        let (log, _rx) = AsyncRequestLog::new(1);

        assert!(log.insert_started(&start("a")).is_ok()); // queued
        assert!(log.insert_started(&start("b")).is_ok()); // dropped, still Ok
    }
}
