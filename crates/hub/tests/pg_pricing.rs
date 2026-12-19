#![cfg(feature = "pg-tests")]
//! `PgPricingStore` against a real Postgres (`mise run test:pg`).

use chrono::NaiveDate;
use hub::adapters::pricing::PricingStore;
use hub::adapters::storage::pg::pricing::PgPricingStore;
use shared::domain::entities::ModelPricing;
use shared::domain::value_objects::{ModelId, PricePerToken};
use sqlx::PgPool;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn row(
    key: &str,
    model: &str,
    input: f64,
    cache_read: Option<f64>,
    synced: NaiveDate,
) -> ModelPricing {
    ModelPricing {
        lookup_key: key.into(),
        model: ModelId::new(model).unwrap(),
        provider_id: "anthropic".into(),
        input_rate: PricePerToken::new(input).unwrap(),
        output_rate: PricePerToken::new(input * 5.0).unwrap(),
        cache_read_rate: cache_read.map(|v| PricePerToken::new(v).unwrap()),
        cache_write_rate: None,
        last_synced: synced,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn upsert_then_load_all_keeps_two_keys(pool: PgPool) {
    let store = PgPricingStore::new(pool);
    let rows = vec![
        row(
            "claude-opus-4",
            "claude-opus-4",
            0.000_015,
            Some(0.000_001_5),
            day(19),
        ),
        row(
            "anthropic/claude-opus-4",
            "claude-opus-4",
            0.000_015,
            Some(0.000_001_5),
            day(19),
        ),
    ];
    assert_eq!(store.upsert_many(&rows).await.unwrap(), 2);

    let mut loaded = store.load_all().await.unwrap();
    loaded.sort_by(|a, b| a.lookup_key.cmp(&b.lookup_key));
    let keys: Vec<_> = loaded.iter().map(|r| r.lookup_key.as_str()).collect();
    assert_eq!(keys, vec!["anthropic/claude-opus-4", "claude-opus-4"]);
    assert_eq!(loaded[1].model.as_str(), "claude-opus-4");
    assert_eq!(loaded[1].input_rate.value(), 0.000_015);
    assert_eq!(loaded[1].cache_read_rate.unwrap().value(), 0.000_001_5);
    assert_eq!(loaded[1].cache_write_rate, None);
    assert_eq!(loaded[1].last_synced, day(19));
    assert_eq!(store.last_sync().await.unwrap(), Some(day(19)));
}

#[sqlx::test(migrations = "./migrations")]
async fn upsert_overwrites_same_key(pool: PgPool) {
    let store = PgPricingStore::new(pool);
    store
        .upsert_many(&[row("gpt-4o", "gpt-4o", 0.000_005, None, day(1))])
        .await
        .unwrap();
    store
        .upsert_many(&[row(
            "gpt-4o",
            "gpt-4o",
            0.000_002_5,
            Some(0.000_001),
            day(2),
        )])
        .await
        .unwrap();

    let loaded = store.load_all().await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].input_rate.value(), 0.000_002_5);
    assert_eq!(loaded[0].cache_read_rate.unwrap().value(), 0.000_001);
    assert_eq!(store.last_sync().await.unwrap(), Some(day(2)));
}

#[sqlx::test(migrations = "./migrations")]
async fn empty_store_has_no_last_sync(pool: PgPool) {
    let store = PgPricingStore::new(pool);
    assert_eq!(store.last_sync().await.unwrap(), None);
    assert_eq!(store.upsert_many(&[]).await.unwrap(), 0);
}

/// LiteLLM can yield the same key twice in one sync (a raw `openai/gpt-4o`
/// entry and the composed key of a bare `gpt-4o`); the last one wins.
#[sqlx::test(migrations = "./migrations")]
async fn upsert_tolerates_duplicate_keys_in_one_batch(pool: PgPool) {
    let store = PgPricingStore::new(pool);
    store
        .upsert_many(&[
            row("openai/gpt-4o", "openai/gpt-4o", 0.000_001, None, day(3)),
            row("openai/gpt-4o", "gpt-4o", 0.000_002, None, day(3)),
        ])
        .await
        .unwrap();
    let loaded = store.load_all().await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].input_rate.value(), 0.000_002);
}
