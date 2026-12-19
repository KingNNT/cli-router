//! In-memory storage adapters. They keep `cargo test --workspace` free of a
//! database and back tests of everything above the storage ports.

use crate::application::errors::ProxyError;
use crate::application::ports::{
    ConfigRepository, ModelBreakdownRow, QuotaSeedRow, RequestLogPort, RequestLogReadPort,
    RequestLogWriter, TranslationCounts,
};
use crate::config::{Config, ConfigError};
use crate::domain::{
    DailyTotal, ModelTotal, RequestRow, RequestScope, RequestStart, RequestUsage, UsageSummary,
};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// `ConfigRepository` holding one config in memory.
pub struct InMemoryConfigRepository {
    current: Mutex<Config>,
    saved: Mutex<Option<Config>>,
}

impl InMemoryConfigRepository {
    pub fn new(initial: Config) -> Self {
        Self {
            current: Mutex::new(initial),
            saved: Mutex::new(None),
        }
    }

    /// The last config passed to `save`, if any.
    pub fn saved(&self) -> Option<Config> {
        self.saved.lock().expect("config mutex poisoned").clone()
    }
}

#[async_trait]
impl ConfigRepository for InMemoryConfigRepository {
    async fn load(&self) -> Result<Config, ConfigError> {
        Ok(self.current.lock().expect("config mutex poisoned").clone())
    }

    async fn save(&self, config: &Config) -> Result<(), ConfigError> {
        *self.current.lock().expect("config mutex poisoned") = config.clone();
        *self.saved.lock().expect("config mutex poisoned") = Some(config.clone());
        Ok(())
    }
}

/// Request log kept in a `Vec`. Writes are synchronous (it is also a
/// `RequestLogPort`), so tests see rows as soon as a request finishes.
/// Aggregates follow the SQL adapter: only `completed` rows, inclusive
/// ranges, days bucketed in UTC.
#[derive(Default)]
pub struct InMemoryRequestLog {
    rows: Mutex<Vec<RequestRow>>,
}

impl InMemoryRequestLog {
    pub fn new() -> Self {
        Self::default()
    }

    fn rows(&self) -> std::sync::MutexGuard<'_, Vec<RequestRow>> {
        self.rows.lock().expect("request log mutex poisoned")
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut RequestRow)) {
        if let Some(row) = self.rows().iter_mut().find(|r| r.id == id) {
            f(row);
        }
    }

    fn completed_in(&self, from_ms: i64, to_ms: i64, scope: &RequestScope) -> Vec<RequestRow> {
        self.rows()
            .iter()
            .filter(|r| in_scope(r, scope))
            .filter(|r| r.status == "completed" && (from_ms..=to_ms).contains(&r.started_at_ms))
            .cloned()
            .collect()
    }
}

fn in_scope(row: &RequestRow, scope: &RequestScope) -> bool {
    scope.user_id.is_none_or(|u| row.user_id == Some(u))
        && scope.api_key_id.is_none_or(|k| row.api_key_id == Some(k))
}

fn apply_usage(row: &mut RequestRow, usage: &RequestUsage) {
    row.input_tokens = usage.input_tokens.map(|v| v as i64);
    row.output_tokens = usage.output_tokens.map(|v| v as i64);
    row.cache_read_tokens = usage.cache_read_tokens.map(|v| v as i64);
    row.cache_creation_tokens = usage.cache_creation_tokens.map(|v| v as i64);
    row.cost_usd = usage.cost_usd;
    if let Some(p) = &usage.provider {
        row.provider = p.clone();
    }
    row.upstream_model = usage.upstream_model.clone();
}

fn n(v: Option<i64>) -> u64 {
    v.unwrap_or(0).max(0) as u64
}

impl RequestLogPort for InMemoryRequestLog {
    fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
        self.rows().push(RequestRow {
            id: start.id.clone(),
            user_id: start.user_id,
            api_key_id: start.api_key_id,
            started_at_ms: start.started_at,
            finished_at_ms: None,
            provider: start.provider.clone(),
            model: start.model.clone(),
            status: "started".into(),
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            cost_usd: None,
            error_message: None,
            translation_direction: None,
            upstream_model: None,
        });
        Ok(())
    }

    fn complete(&self, id: &str, finished_at: i64, usage: &RequestUsage) -> Result<(), ProxyError> {
        self.update(id, |r| {
            r.status = "completed".into();
            r.finished_at_ms = Some(finished_at);
            r.translation_direction = usage.translation_direction.clone();
            apply_usage(r, usage);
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
        self.update(id, |r| {
            r.status = "errored".into();
            r.finished_at_ms = Some(finished_at);
            r.error_message = Some(error_message.to_string());
            apply_usage(r, usage);
        });
        Ok(())
    }
}

#[async_trait]
impl RequestLogWriter for InMemoryRequestLog {
    async fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
        RequestLogPort::insert_started(self, start)
    }

    async fn complete(
        &self,
        id: &str,
        finished_at: i64,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        RequestLogPort::complete(self, id, finished_at, usage)
    }

    async fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        RequestLogPort::fail(self, id, finished_at, error_message, usage)
    }

    async fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut swept = 0;
        for r in self.rows().iter_mut() {
            if r.status == "started" && r.started_at_ms < cutoff_ms {
                r.status = "errored".into();
                r.finished_at_ms = Some(now);
                r.error_message = Some("request timed out (stale sweeper)".into());
                swept += 1;
            }
        }
        Ok(swept)
    }
}

#[async_trait]
impl RequestLogReadPort for InMemoryRequestLog {
    async fn total_count(&self) -> Result<u64, ProxyError> {
        Ok(self.rows().len() as u64)
    }

    async fn count_by_provider(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
        let mut out = BTreeMap::new();
        for r in self.rows().iter() {
            *out.entry(r.provider.clone()).or_insert(0) += 1;
        }
        Ok(out)
    }

    async fn count_by_status(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
        let mut out = BTreeMap::new();
        for r in self.rows().iter() {
            *out.entry(r.status.clone()).or_insert(0) += 1;
        }
        Ok(out)
    }

    async fn count_in(&self, scope: &RequestScope) -> Result<u64, ProxyError> {
        Ok(self.rows().iter().filter(|r| in_scope(r, scope)).count() as u64)
    }

    async fn recent(
        &self,
        limit: u32,
        offset: u32,
        scope: &RequestScope,
    ) -> Result<Vec<RequestRow>, ProxyError> {
        let mut rows: Vec<RequestRow> = self
            .rows()
            .iter()
            .filter(|r| in_scope(r, scope))
            .cloned()
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.started_at_ms));
        Ok(rows
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect())
    }

    async fn summarize(
        &self,
        from_ms: i64,
        to_ms: i64,
        scope: &RequestScope,
    ) -> Result<UsageSummary, ProxyError> {
        let rows = self.completed_in(from_ms, to_ms, scope);
        let mut daily: BTreeMap<String, DailyTotal> = BTreeMap::new();
        let mut models: BTreeMap<(String, String), ModelTotal> = BTreeMap::new();
        for r in &rows {
            let date = chrono::DateTime::from_timestamp_millis(r.started_at_ms)
                .map(|t| t.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let d = daily.entry(date.clone()).or_insert_with(|| DailyTotal {
                date,
                requests: 0,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_creation_tokens: 0,
                cost_usd: 0.0,
            });
            d.requests += 1;
            d.input_tokens += n(r.input_tokens);
            d.output_tokens += n(r.output_tokens);
            d.cache_read_tokens += n(r.cache_read_tokens);
            d.cache_creation_tokens += n(r.cache_creation_tokens);
            d.cost_usd += r.cost_usd.unwrap_or(0.0);

            let m = models
                .entry((r.model.clone(), r.provider.clone()))
                .or_insert_with(|| ModelTotal {
                    model: r.model.clone(),
                    provider: r.provider.clone(),
                    requests: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    cache_creation_tokens: 0,
                    cost_usd: 0.0,
                });
            m.requests += 1;
            m.input_tokens += n(r.input_tokens);
            m.output_tokens += n(r.output_tokens);
            m.cache_read_tokens += n(r.cache_read_tokens);
            m.cache_creation_tokens += n(r.cache_creation_tokens);
            m.cost_usd += r.cost_usd.unwrap_or(0.0);
        }
        let mut models: Vec<ModelTotal> = models.into_values().collect();
        models.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| a.model.cmp(&b.model))
        });
        Ok(UsageSummary {
            from_ms,
            to_ms,
            daily: daily.into_values().collect(),
            models,
        })
    }

    async fn quota_seed(&self, cutoff_ms: i64) -> Result<Vec<QuotaSeedRow>, ProxyError> {
        Ok(self
            .rows()
            .iter()
            .filter(|r| r.status == "completed" && r.started_at_ms > cutoff_ms)
            .map(|r| QuotaSeedRow {
                provider: r.provider.clone(),
                started_at_ms: r.started_at_ms,
                input_tokens: r.input_tokens.map(|v| v.max(0) as u64),
                output_tokens: r.output_tokens.map(|v| v.max(0) as u64),
            })
            .collect())
    }

    async fn count_translations(&self) -> Result<TranslationCounts, ProxyError> {
        let mut counts = TranslationCounts::default();
        for r in self.rows().iter() {
            let Some(dir) = &r.translation_direction else {
                continue;
            };
            *counts.by_direction.entry(dir.clone()).or_insert(0) += 1;
            match r.status.as_str() {
                "completed" => counts.completed += 1,
                "errored" => counts.failed += 1,
                _ => {}
            }
        }
        Ok(counts)
    }

    async fn model_breakdown(
        &self,
        provider: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<ModelBreakdownRow>, ProxyError> {
        let mut by_model: BTreeMap<String, ModelBreakdownRow> = BTreeMap::new();
        for r in self
            .completed_in(from_ms, to_ms, &RequestScope::default())
            .iter()
            .filter(|r| r.provider == provider)
        {
            let row = by_model
                .entry(r.model.clone())
                .or_insert_with(|| ModelBreakdownRow {
                    model: r.model.clone(),
                    tokens: 0,
                    calls: 0,
                    cost_usd: 0.0,
                });
            row.tokens += n(r.input_tokens) + n(r.output_tokens);
            row.calls += 1;
            row.cost_usd += r.cost_usd.unwrap_or(0.0);
        }
        let mut rows: Vec<_> = by_model.into_values().collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.tokens));
        Ok(rows)
    }

    async fn monthly_cost(&self, provider: &str) -> Result<f64, ProxyError> {
        let now = chrono::Utc::now().timestamp_millis();
        Ok(self
            .completed_in(now - 30 * 24 * 3600 * 1000, now, &RequestScope::default())
            .iter()
            .filter(|r| r.provider == provider)
            .map(|r| r.cost_usd.unwrap_or(0.0))
            .sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn in_memory_config_round_trips() {
        let mut cfg = Config::default();
        let repo = InMemoryConfigRepository::new(cfg.clone());
        assert!(repo.saved().is_none());
        cfg.port = 9999;
        repo.save(&cfg).await.unwrap();
        assert_eq!(repo.load().await.unwrap().port, 9999);
        assert_eq!(repo.saved().unwrap().port, 9999);
    }

    fn start(id: &str, started_at: i64) -> RequestStart {
        RequestStart {
            id: id.into(),
            user_id: None,
            api_key_id: None,
            provider: "router".into(),
            model: "smart".into(),
            started_at,
        }
    }

    #[tokio::test]
    async fn in_memory_log_complete_after_start_updates_row() {
        let log = InMemoryRequestLog::new();
        RequestLogPort::insert_started(&log, &start("r1", 5)).unwrap();
        RequestLogPort::complete(
            &log,
            "r1",
            9,
            &RequestUsage {
                input_tokens: Some(3),
                provider: Some("zai".into()),
                upstream_model: Some("glm-5".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let row = log
            .recent(1, 0, &Default::default())
            .await
            .unwrap()
            .remove(0);
        assert_eq!(row.status, "completed");
        assert_eq!(row.finished_at_ms, Some(9));
        assert_eq!(row.input_tokens, Some(3));
        assert_eq!(row.provider, "zai");
        assert_eq!(row.upstream_model.as_deref(), Some("glm-5"));
    }

    #[tokio::test]
    async fn in_memory_log_summarize_totals() {
        let log = InMemoryRequestLog::new();
        for (id, at, cost) in [("a", 1_000, 1.0), ("b", 2_000, 2.0), ("c", 3_000, 4.0)] {
            RequestLogPort::insert_started(&log, &start(id, at)).unwrap();
            RequestLogPort::complete(
                &log,
                id,
                at,
                &RequestUsage {
                    output_tokens: Some(10),
                    cost_usd: Some(cost),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        RequestLogPort::insert_started(&log, &start("open", 2_000)).unwrap();

        let s = log
            .summarize(1_000, 2_000, &Default::default())
            .await
            .unwrap();
        assert_eq!(s.daily.len(), 1);
        assert_eq!(s.daily[0].date, "1970-01-01");
        assert_eq!(s.daily[0].requests, 2, "inclusive range, completed only");
        assert_eq!(s.daily[0].output_tokens, 20);
        assert!((s.models[0].cost_usd - 3.0).abs() < 1e-9);
    }
}
