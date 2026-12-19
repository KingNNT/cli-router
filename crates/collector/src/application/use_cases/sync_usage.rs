//! Sends each source's rows since its watermark to the hub, in batches, and
//! advances the watermark only after the hub acknowledges a batch.

use std::sync::Arc;

use crate::application::dto::SourceKind;
use crate::application::ports::{IngestPort, UsageSource, WatermarkStore};

/// Rows per request; the hub accepts at most 1000.
pub const BATCH: usize = 500;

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
        sources
            .iter()
            .map(|s| self.sync_one(s.as_ref(), watermarks))
            .collect()
    }

    fn sync_one(
        &self,
        source: &dyn UsageSource,
        watermarks: &mut dyn WatermarkStore,
    ) -> SourceReport {
        let kind = source.kind();
        let mut report = SourceReport {
            kind,
            sent: 0,
            error: None,
        };
        let rows = match source.rows_since(watermarks.get(kind)) {
            Ok(rows) => rows,
            Err(e) => {
                report.error = Some(e.to_string());
                return report;
            }
        };
        for batch in rows.chunks(BATCH) {
            let result = self.ingest.send(&self.machine_name, batch).and_then(|n| {
                let newest = batch.iter().map(|r| r.occurred_at_ms).max().unwrap_or(0);
                watermarks.set(kind, newest).map(|_| n)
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
    use shared::domain::value_objects::{ModelId, TokenBreakdown};

    struct Rows(SourceKind, Vec<CollectedRow>);

    impl UsageSource for Rows {
        fn kind(&self) -> SourceKind {
            self.0
        }
        fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError> {
            Ok(self
                .1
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

    fn rows(kind: SourceKind, n: i64) -> Arc<dyn UsageSource> {
        let rows = (1..=n)
            .map(|i| CollectedRow {
                source: kind,
                source_message_id: format!("m{i}"),
                session_id: "s".into(),
                project: "/p".into(),
                model: ModelId::new("m").unwrap(),
                provider: "p".into(),
                occurred_at_ms: i,
                tokens: TokenBreakdown::default(),
                source_cost_usd: None,
            })
            .collect();
        Arc::new(Rows(kind, rows))
    }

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
    fn an_unchanged_source_sends_only_the_boundary() {
        let hub = Arc::new(Hub::default());
        let mut marks = Marks::default();
        let sync = SyncUsage::new(hub.clone(), "laptop".into());
        let src = [rows(SourceKind::OpenCode, 3)];
        sync.run(&src, &mut marks);
        let again = sync.run(&src, &mut marks);
        assert_eq!(again[0].sent, 1, "only the row at the watermark is resent");
        assert_eq!(*hub.batches.lock().unwrap(), [3, 1]);
    }
}
