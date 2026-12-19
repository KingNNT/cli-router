//! Model pricing on the server: a Postgres table, an in-memory snapshot the
//! request path reads, and the LiteLLM sync that refreshes both.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use chrono::NaiveDate;
use shared::application::errors::ApplicationError;
use shared::application::ports::{PricingRepository, PricingSource};
use shared::domain::entities::ModelPricing;

use crate::application::errors::ProxyError;

/// Durable pricing rows, keyed by `lookup_key`.
#[async_trait]
pub trait PricingStore: Send + Sync {
    async fn load_all(&self) -> Result<Vec<ModelPricing>, ProxyError>;
    /// Insert or replace each row by `lookup_key`; returns the rows written.
    async fn upsert_many(&self, rows: &[ModelPricing]) -> Result<usize, ProxyError>;
    /// The newest `last_synced` date, or `None` when the table is empty.
    async fn last_sync(&self) -> Result<Option<NaiveDate>, ProxyError>;
}

/// Pricing held in memory so cost lookups never touch the database.
#[derive(Default)]
pub struct PricingSnapshot {
    rows: RwLock<HashMap<String, ModelPricing>>,
}

impl PricingSnapshot {
    pub fn new(rows: Vec<ModelPricing>) -> Self {
        let me = Self::default();
        me.replace(rows);
        me
    }

    /// Swap in a whole new set of rows.
    pub fn replace(&self, rows: Vec<ModelPricing>) {
        let map = rows
            .into_iter()
            .map(|r| (r.lookup_key.clone(), r))
            .collect();
        *self.rows.write().expect("pricing snapshot poisoned") = map;
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<String, ModelPricing>> {
        self.rows.read().expect("pricing snapshot poisoned")
    }
}

impl PricingRepository for PricingSnapshot {
    fn upsert_many(&self, rows: &[ModelPricing]) -> Result<usize, ApplicationError> {
        let mut map = self.rows.write().expect("pricing snapshot poisoned");
        for r in rows {
            map.insert(r.lookup_key.clone(), r.clone());
        }
        Ok(rows.len())
    }

    fn find_many(
        &self,
        keys: &[String],
    ) -> Result<HashMap<String, ModelPricing>, ApplicationError> {
        let map = self.read();
        Ok(keys
            .iter()
            .filter_map(|k| map.get(k).map(|r| (k.clone(), r.clone())))
            .collect())
    }

    fn list(&self) -> Result<Vec<ModelPricing>, ApplicationError> {
        Ok(self.read().values().cloned().collect())
    }

    fn last_sync(&self) -> Result<Option<NaiveDate>, ApplicationError> {
        Ok(self.read().values().map(|r| r.last_synced).max())
    }
}

/// Fetch prices from `source`, store them, and reload `snapshot` from the
/// store. Any failure leaves the snapshot as it was.
pub async fn run_pricing_sync(
    source: Arc<dyn PricingSource>,
    store: Arc<dyn PricingStore>,
    snapshot: Arc<PricingSnapshot>,
) -> Result<usize, String> {
    let rows = tokio::task::spawn_blocking(move || source.fetch_all())
        .await
        .map_err(|e| format!("pricing fetch task failed: {e}"))?
        .map_err(|e| format!("pricing fetch failed: {e}"))?;
    let written = store
        .upsert_many(&rows)
        .await
        .map_err(|e| format!("pricing store failed: {e}"))?;
    let all = store
        .load_all()
        .await
        .map_err(|e| format!("pricing reload failed: {e}"))?;
    snapshot.replace(all);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::domain::value_objects::{ModelId, PricePerToken};
    use std::sync::Mutex;

    fn row(key: &str, model: &str) -> ModelPricing {
        ModelPricing {
            lookup_key: key.into(),
            model: ModelId::new(model).unwrap(),
            provider_id: "anthropic".into(),
            input_rate: PricePerToken::new(0.000_003).unwrap(),
            output_rate: PricePerToken::new(0.000_015).unwrap(),
            cache_read_rate: None,
            cache_write_rate: None,
            last_synced: NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
        }
    }

    struct FailingSource;
    impl PricingSource for FailingSource {
        fn fetch_all(&self) -> Result<Vec<ModelPricing>, ApplicationError> {
            Err(ApplicationError::InvalidInput("network down".into()))
        }
    }

    struct FixedSource(Vec<ModelPricing>);
    impl PricingSource for FixedSource {
        fn fetch_all(&self) -> Result<Vec<ModelPricing>, ApplicationError> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct MemStore {
        rows: Mutex<HashMap<String, ModelPricing>>,
    }
    #[async_trait]
    impl PricingStore for MemStore {
        async fn load_all(&self) -> Result<Vec<ModelPricing>, ProxyError> {
            Ok(self.rows.lock().unwrap().values().cloned().collect())
        }
        async fn upsert_many(&self, rows: &[ModelPricing]) -> Result<usize, ProxyError> {
            let mut m = self.rows.lock().unwrap();
            for r in rows {
                m.insert(r.lookup_key.clone(), r.clone());
            }
            Ok(rows.len())
        }
        async fn last_sync(&self) -> Result<Option<NaiveDate>, ProxyError> {
            Ok(None)
        }
    }

    #[test]
    fn snapshot_find_many_hits_both_keys() {
        let snap = PricingSnapshot::new(vec![
            row("claude-opus-4", "claude-opus-4"),
            row("anthropic/claude-opus-4", "claude-opus-4"),
        ]);
        let hits = snap
            .find_many(&[
                "anthropic/claude-opus-4".into(),
                "claude-opus-4".into(),
                "missing".into(),
            ])
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.contains_key("anthropic/claude-opus-4"));
        assert!(hits.contains_key("claude-opus-4"));
        assert_eq!(
            snap.last_sync().unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 19)
        );
    }

    #[tokio::test]
    async fn failed_sync_keeps_old_snapshot() {
        let snap = Arc::new(PricingSnapshot::new(vec![row("old", "old")]));
        let store = Arc::new(MemStore::default());
        let err = run_pricing_sync(Arc::new(FailingSource), store.clone(), snap.clone())
            .await
            .unwrap_err();
        assert!(err.contains("network down"), "{err}");
        let keys: Vec<_> = snap
            .list()
            .unwrap()
            .into_iter()
            .map(|r| r.lookup_key)
            .collect();
        assert_eq!(keys, vec!["old"]);
        assert!(store.load_all().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn sync_stores_rows_and_reloads_snapshot() {
        let snap = Arc::new(PricingSnapshot::default());
        let store = Arc::new(MemStore::default());
        store.upsert_many(&[row("kept", "kept")]).await.unwrap();
        let source = Arc::new(FixedSource(vec![row("new", "new")]));
        assert_eq!(
            run_pricing_sync(source, store, snap.clone()).await.unwrap(),
            1
        );
        let mut keys: Vec<_> = snap
            .list()
            .unwrap()
            .into_iter()
            .map(|r| r.lookup_key)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec!["kept", "new"],
            "snapshot reloads the whole table"
        );
    }
}
