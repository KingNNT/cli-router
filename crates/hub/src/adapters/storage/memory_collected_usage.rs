//! `InMemoryCollectedUsage` — collected usage rows held in memory, for tests
//! and runs without Postgres. Days are UTC.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use async_trait::async_trait;

use crate::application::errors::ProxyError;
use crate::application::ports::CollectedUsagePort;
use crate::domain::collected_usage::{
    CollectedRow, CollectedSummary, CollectedTotal, UsageSourceKind,
};

type Identity = (String, UsageSourceKind, String);

#[derive(Default)]
pub struct InMemoryCollectedUsage {
    rows: Mutex<HashMap<Identity, (Option<i64>, CollectedRow)>>,
}

/// One pre-aggregated group: its day, model and `machine/source` keys, and
/// its sums (`key` unused).
pub type SummaryGroup = (String, String, String, CollectedTotal);

/// Folds groups into the three summary views: days ascending, models and
/// machines by cost descending (then key).
pub fn summarize_groups(
    from_ms: i64,
    to_ms: i64,
    groups: impl Iterator<Item = SummaryGroup>,
) -> CollectedSummary {
    let mut daily: BTreeMap<String, CollectedTotal> = BTreeMap::new();
    let mut models: BTreeMap<String, CollectedTotal> = BTreeMap::new();
    let mut machines: BTreeMap<String, CollectedTotal> = BTreeMap::new();
    for (day, model, machine, sums) in groups {
        for (map, key) in [
            (&mut daily, day),
            (&mut models, model),
            (&mut machines, machine),
        ] {
            map.entry(key.clone())
                .or_insert_with(|| CollectedTotal::new(key))
                .merge(&sums);
        }
    }
    let by_cost = |m: BTreeMap<String, CollectedTotal>| {
        let mut v: Vec<_> = m.into_values().collect();
        v.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| a.key.cmp(&b.key))
        });
        v
    };
    CollectedSummary {
        from_ms,
        to_ms,
        daily: daily.into_values().collect(),
        models: by_cost(models),
        machines: by_cost(machines),
    }
}

#[async_trait]
impl CollectedUsagePort for InMemoryCollectedUsage {
    async fn upsert(
        &self,
        user_id: Option<i64>,
        rows: &[CollectedRow],
    ) -> Result<usize, ProxyError> {
        let mut map = self.rows.lock().expect("collected usage poisoned");
        let mut written = 0;
        for r in rows {
            let id = (
                r.machine_name.clone(),
                r.source,
                r.source_message_id.clone(),
            );
            if map.get(&id).is_some_and(|(owner, _)| *owner != user_id) {
                continue;
            }
            map.insert(id, (user_id, r.clone()));
            written += 1;
        }
        Ok(written)
    }

    async fn summarize(
        &self,
        from_ms: i64,
        to_ms: i64,
        user_id: Option<i64>,
    ) -> Result<CollectedSummary, ProxyError> {
        let map = self.rows.lock().expect("collected usage poisoned");
        let rows = map
            .values()
            .filter(|(owner, r)| {
                (user_id.is_none() || *owner == user_id)
                    && (from_ms..=to_ms).contains(&r.occurred_at_ms)
            })
            .map(|(_, r)| r);
        let groups = rows.map(|r| {
            let day = chrono::DateTime::from_timestamp_millis(r.occurred_at_ms)
                .map(|t| t.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let mut one = CollectedTotal::default();
            one.add(r);
            (
                day,
                r.model.clone(),
                format!("{}/{}", r.machine_name, r.source.as_str()),
                one,
            )
        });
        Ok(summarize_groups(from_ms, to_ms, groups))
    }
}

#[cfg(any(test, feature = "pg-tests"))]
pub mod contract {
    //! Behaviour every `CollectedUsagePort` adapter must show; the Pg tests
    //! run the same checks.
    use crate::application::ports::CollectedUsagePort;
    use crate::domain::collected_usage::{CollectedRow, UsageSourceKind};

    /// 2025-12-01T10:00:00Z
    pub const DAY1: i64 = 1_764_583_200_000;
    pub const DAY_MS: i64 = 86_400_000;

    pub fn row(id: &str, at: i64, model: &str, cost: Option<f64>) -> CollectedRow {
        CollectedRow {
            machine_name: "laptop".into(),
            source: UsageSourceKind::ClaudeCode,
            source_message_id: id.into(),
            session_id: "s1".into(),
            project: "/p".into(),
            model: model.into(),
            provider: "anthropic".into(),
            occurred_at_ms: at,
            input_tokens: 10,
            output_tokens: 20,
            reasoning_tokens: 0,
            cache_read_tokens: 1,
            cache_write_tokens: 2,
            source_cost_usd: None,
            cost_usd: cost,
        }
    }

    pub async fn same_identity_twice_keeps_one_row(s: &dyn CollectedUsagePort) {
        s.upsert(Some(1), &[row("m1", DAY1, "opus", Some(1.0))])
            .await
            .unwrap();
        let mut again = row("m1", DAY1, "opus", Some(2.0));
        again.output_tokens = 30;
        s.upsert(Some(1), &[again]).await.unwrap();
        let sum = s.summarize(0, i64::MAX, None).await.unwrap();
        assert_eq!(sum.daily.len(), 1);
        assert_eq!(sum.daily[0].messages, 1);
        assert_eq!(sum.daily[0].output_tokens, 30);
        assert!((sum.daily[0].cost_usd - 2.0).abs() < 1e-9);
    }

    pub async fn summary_groups_by_day_model_and_machine(s: &dyn CollectedUsagePort) {
        let mut codex = row("c1", DAY1 + DAY_MS, "gpt-5", Some(4.0));
        codex.source = UsageSourceKind::Codex;
        codex.machine_name = "desktop".into();
        s.upsert(
            Some(1),
            &[
                row("m1", DAY1, "opus", Some(1.0)),
                row("m2", DAY1, "opus", Some(1.0)),
                codex,
            ],
        )
        .await
        .unwrap();
        let sum = s.summarize(0, i64::MAX, None).await.unwrap();
        let days: Vec<_> = sum
            .daily
            .iter()
            .map(|d| (d.key.as_str(), d.messages))
            .collect();
        assert_eq!(days, [("2025-12-01", 2), ("2025-12-02", 1)]);
        let models: Vec<_> = sum
            .models
            .iter()
            .map(|m| (m.key.as_str(), m.messages))
            .collect();
        assert_eq!(models, [("gpt-5", 1), ("opus", 2)]);
        let machines: Vec<_> = sum.machines.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(machines, ["desktop/codex", "laptop/claude_code"]);
        assert_eq!(sum.daily[0].input_tokens, 20);
        assert_eq!(sum.daily[0].cache_write_tokens, 4);
    }

    pub async fn summary_falls_back_to_the_source_cost(s: &dyn CollectedUsagePort) {
        let mut a = row("a", DAY1, "unpriced", None);
        a.source_cost_usd = Some(0.5);
        let b = row("b", DAY1, "unpriced", None);
        s.upsert(None, &[a, b]).await.unwrap();
        let sum = s.summarize(0, i64::MAX, None).await.unwrap();
        assert!((sum.daily[0].cost_usd - 0.5).abs() < 1e-9);
        assert!(sum.models[0].cost_usd.is_finite());
    }

    pub async fn summary_scopes_to_one_user(s: &dyn CollectedUsagePort) {
        s.upsert(Some(1), &[row("mine", DAY1, "opus", Some(1.0))])
            .await
            .unwrap();
        s.upsert(Some(2), &[row("theirs", DAY1, "opus", Some(1.0))])
            .await
            .unwrap();
        let mine = s.summarize(0, i64::MAX, Some(1)).await.unwrap();
        assert_eq!(mine.daily[0].messages, 1);
        let all = s.summarize(0, i64::MAX, None).await.unwrap();
        assert_eq!(all.daily[0].messages, 2);
        let range = s.summarize(DAY1 + 1, i64::MAX, None).await.unwrap();
        assert!(range.daily.is_empty());
    }

    /// Another user's key sending the same identity leaves the row where it is.
    pub async fn another_user_cannot_take_over_a_row(s: &dyn CollectedUsagePort) {
        s.upsert(Some(1), &[row("m1", DAY1, "opus", Some(1.0))])
            .await
            .unwrap();
        s.upsert(Some(2), &[row("m1", DAY1, "opus", Some(9.0))])
            .await
            .unwrap();
        let mine = s.summarize(0, i64::MAX, Some(1)).await.unwrap();
        assert_eq!(mine.daily[0].messages, 1);
        assert_eq!(mine.daily[0].cost_usd, 1.0);
        let theirs = s.summarize(0, i64::MAX, Some(2)).await.unwrap();
        assert!(theirs.daily.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::contract;
    use super::*;

    #[tokio::test]
    async fn ingesting_the_same_identity_twice_keeps_one_row() {
        contract::same_identity_twice_keeps_one_row(&InMemoryCollectedUsage::default()).await;
    }

    #[tokio::test]
    async fn summary_groups_by_day_model_and_machine() {
        contract::summary_groups_by_day_model_and_machine(&InMemoryCollectedUsage::default()).await;
    }

    #[tokio::test]
    async fn summary_falls_back_to_the_source_cost() {
        contract::summary_falls_back_to_the_source_cost(&InMemoryCollectedUsage::default()).await;
    }

    #[tokio::test]
    async fn summary_scopes_to_one_user() {
        contract::summary_scopes_to_one_user(&InMemoryCollectedUsage::default()).await;
    }

    #[tokio::test]
    async fn another_user_cannot_take_over_a_row() {
        contract::another_user_cannot_take_over_a_row(&InMemoryCollectedUsage::default()).await;
    }
}
