//! Sends each source's rows since its watermark to the hub, in batches, and
//! advances the watermark only after the hub acknowledges a batch.

use std::sync::Arc;

use crate::application::dto::SourceKind;
use crate::application::ports::{IngestPort, UsageSource, WatermarkStore};

/// Rows per request; the hub accepts at most 1000.
pub const BATCH: usize = 500;

/// How far behind its watermark a source is read again. A message can be
/// stamped when it starts and finish later (OpenCode fills tokens at the
/// end of a step), and parallel sessions append out of timestamp order;
/// re-sending is an idempotent upsert on the hub, so the margin costs only
/// bandwidth.
pub const LOOKBACK_MS: i64 = 6 * 3_600_000;

#[derive(Debug, Clone, PartialEq)]
pub struct SourceReport {
    pub kind: SourceKind,
    /// Rows the hub acknowledged in this run.
    pub sent: usize,
    /// Why the source stopped early, if it did.
    pub error: Option<String>,
}

pub struct SyncUsage {
    ingest: Arc<dyn IngestPort>,
    machine_name: String,
}

impl SyncUsage {
    pub fn new(ingest: Arc<dyn IngestPort>, machine_name: String) -> Self {
        Self {
            ingest,
            machine_name,
        }
    }

    /// One report per source. A failing source stops at its last
    /// acknowledged batch; the others still run.
    pub fn run(
        &self,
        sources: &[Arc<dyn UsageSource>],
        watermarks: &mut dyn WatermarkStore,
    ) -> Vec<SourceReport> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(i64::MAX, |d| d.as_millis() as i64);
        self.run_at(sources, watermarks, now_ms)
    }

    /// [`run`](Self::run) with the clock given: a watermark never moves past
    /// `now_ms`, so one row with a skewed future timestamp cannot hide
    /// every row until that time.
    pub fn run_at(
        &self,
        sources: &[Arc<dyn UsageSource>],
        watermarks: &mut dyn WatermarkStore,
        now_ms: i64,
    ) -> Vec<SourceReport> {
        sources
            .iter()
            .map(|s| self.sync_one(s.as_ref(), watermarks, now_ms))
            .collect()
    }

    fn sync_one(
        &self,
        source: &dyn UsageSource,
        watermarks: &mut dyn WatermarkStore,
        now_ms: i64,
    ) -> SourceReport {
        let kind = source.kind();
        let mut report = SourceReport {
            kind,
            sent: 0,
            error: None,
        };
        let mark = watermarks.get(kind);
        let rows = match source.rows_since(mark.saturating_sub(LOOKBACK_MS)) {
            Ok(rows) => rows,
            Err(e) => {
                report.error = Some(e.to_string());
                return report;
            }
        };
        for batch in rows.chunks(BATCH) {
            let result = self.ingest.send(&self.machine_name, batch).and_then(|n| {
                let newest = batch
                    .iter()
                    .map(|r| r.occurred_at_ms)
                    .max()
                    .unwrap_or(0)
                    .min(now_ms);
                if newest > watermarks.get(kind) {
                    watermarks.set(kind, newest)?;
                }
                Ok(n)
            });
            match result {
                Ok(n) => report.sent += n,
                Err(e) => {
                    report.error = Some(e.to_string());
                    break;
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    use crate::application::dto::CollectedRow;
    use shared::application::errors::ApplicationError;
    use shared::domain::value_objects::{ModelId, TokenBreakdown, TokenCount};

    struct Rows(SourceKind, Mutex<Vec<CollectedRow>>);

    impl UsageSource for Rows {
        fn kind(&self) -> SourceKind {
            self.0
        }
        fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError> {
            Ok(self
                .1
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.occurred_at_ms >= since_ms)
                .cloned()
                .collect())
        }
    }

    /// Records batches; fails the call numbered `fail_on` (0-based).
    #[derive(Default)]
    struct Hub {
        batches: Mutex<Vec<usize>>,
        /// `(id, output tokens)` of every row the hub accepted.
        rows: Mutex<Vec<(String, u64)>>,
        fail_on: Option<usize>,
    }

    impl IngestPort for Hub {
        fn send(&self, _: &str, rows: &[CollectedRow]) -> Result<usize, ApplicationError> {
            let mut b = self.batches.lock().unwrap();
            if self.fail_on == Some(b.len()) {
                b.push(0);
                return Err(ApplicationError::InvalidInput("hub down".into()));
            }
            b.push(rows.len());
            self.rows.lock().unwrap().extend(
                rows.iter()
                    .map(|r| (r.source_message_id.clone(), r.tokens.output.value())),
            );
            Ok(rows.len())
        }
    }

    #[derive(Default)]
    struct Marks {
        map: HashMap<SourceKind, i64>,
        saves: usize,
    }

    impl WatermarkStore for Marks {
        fn get(&self, kind: SourceKind) -> i64 {
            self.map.get(&kind).copied().unwrap_or(0)
        }
        fn set(&mut self, kind: SourceKind, ms: i64) -> Result<(), ApplicationError> {
            self.map.insert(kind, ms);
            self.saves += 1;
            Ok(())
        }
    }

    fn row(kind: SourceKind, id: &str, at_ms: i64) -> CollectedRow {
        CollectedRow {
            source: kind,
            source_message_id: id.into(),
            session_id: "s".into(),
            project: "/p".into(),
            model: ModelId::new("m").unwrap(),
            provider: "p".into(),
            occurred_at_ms: at_ms,
            tokens: TokenBreakdown::default(),
            source_cost_usd: None,
        }
    }

    fn rows(kind: SourceKind, n: i64) -> Arc<dyn UsageSource> {
        let rows = (1..=n).map(|i| row(kind, &format!("m{i}"), i)).collect();
        Arc::new(Rows(kind, Mutex::new(rows)))
    }

    const HOUR: i64 = 3_600_000;

    #[test]
    fn sends_rows_in_batches_and_advances_the_watermark() {
        let hub = Arc::new(Hub::default());
        let mut marks = Marks::default();
        let report = SyncUsage::new(hub.clone(), "laptop".into())
            .run(&[rows(SourceKind::Codex, 1200)], &mut marks);
        assert_eq!(*hub.batches.lock().unwrap(), [500, 500, 200]);
        assert_eq!(report[0].sent, 1200);
        assert_eq!(report[0].error, None);
        assert_eq!(marks.get(SourceKind::Codex), 1200);
    }

    #[test]
    fn a_failed_batch_does_not_advance_the_watermark() {
        let hub = Arc::new(Hub {
            fail_on: Some(1),
            ..Hub::default()
        });
        let mut marks = Marks::default();
        let report = SyncUsage::new(hub, "laptop".into()).run(
            &[
                rows(SourceKind::ClaudeCode, 1200),
                rows(SourceKind::Codex, 3),
            ],
            &mut marks,
        );
        assert_eq!(marks.get(SourceKind::ClaudeCode), 500);
        assert_eq!(report[0].sent, 500);
        assert!(report[0].error.as_deref().unwrap().contains("hub down"));
        // The next source still ran.
        assert_eq!(report[1].sent, 3);
        assert_eq!(marks.saves, 2);
    }

    #[test]
    fn a_rerun_resends_only_the_lookback_window() {
        let hub = Arc::new(Hub::default());
        let mut marks = Marks::default();
        let sync = SyncUsage::new(hub.clone(), "laptop".into());
        let kind = SourceKind::OpenCode;
        let src: [Arc<dyn UsageSource>; 1] = [Arc::new(Rows(
            kind,
            Mutex::new(vec![
                row(kind, "old", 100 * HOUR),
                row(kind, "recent", 105 * HOUR),
                row(kind, "newest", 107 * HOUR),
            ]),
        ))];
        sync.run(&src, &mut marks);
        hub.rows.lock().unwrap().clear();
        sync.run(&src, &mut marks);
        let ids: Vec<String> = hub
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.0.clone())
            .collect();
        assert_eq!(
            ids,
            ["recent", "newest"],
            "rows within LOOKBACK_MS of the watermark"
        );
    }

    #[test]
    fn a_message_finished_after_the_watermark_passed_it_is_resent() {
        // OpenCode stamps time.created when a message starts and fills its
        // tokens when it ends; a newer message from another session moves
        // the watermark past it in between.
        let hub = Arc::new(Hub::default());
        let mut marks = Marks::default();
        let sync = SyncUsage::new(hub.clone(), "laptop".into());
        let kind = SourceKind::OpenCode;
        let source = Arc::new(Rows(
            kind,
            Mutex::new(vec![
                row(kind, "parent", 10 * HOUR),
                row(kind, "other-session", 10 * HOUR + 60_000),
            ]),
        ));
        let src: [Arc<dyn UsageSource>; 1] = [source.clone()];
        sync.run(&src, &mut marks);
        source.1.lock().unwrap()[0].tokens.output = TokenCount::new(900);
        hub.rows.lock().unwrap().clear();
        sync.run(&src, &mut marks);
        assert!(
            hub.rows
                .lock()
                .unwrap()
                .contains(&("parent".to_string(), 900)),
            "the finished parent is sent again with its tokens"
        );
    }

    #[test]
    fn a_future_timestamp_does_not_push_the_watermark_past_now() {
        let hub = Arc::new(Hub::default());
        let mut marks = Marks::default();
        let kind = SourceKind::ClaudeCode;
        let now = 1_000 * HOUR;
        let src: [Arc<dyn UsageSource>; 1] = [Arc::new(Rows(
            kind,
            Mutex::new(vec![row(kind, "skewed", now + 30 * 24 * HOUR)]),
        ))];
        SyncUsage::new(hub, "laptop".into()).run_at(&src, &mut marks, now);
        assert_eq!(marks.get(kind), now);
    }
}
