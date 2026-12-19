//! `PgPricingStore` — the `pricing` table. Rows are written exactly as the
//! source produces them, so a model keeps both its raw and its
//! provider-composed `lookup_key`.

use async_trait::async_trait;
use chrono::NaiveDate;
use shared::domain::entities::ModelPricing;
use shared::domain::value_objects::{ModelId, PricePerToken};
use sqlx::PgPool;

use crate::adapters::pricing::PricingStore;
use crate::application::errors::ProxyError;

pub struct PgPricingStore {
    pool: PgPool,
}

impl PgPricingStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn rate(v: f64) -> Option<PricePerToken> {
    PricePerToken::new(v).ok()
}

#[async_trait]
impl PricingStore for PgPricingStore {
    async fn load_all(&self) -> Result<Vec<ModelPricing>, ProxyError> {
        let rows = sqlx::query!(
            "SELECT lookup_key, model_id, provider_id, input_per_token, output_per_token, \
                    cache_read_per_token, cache_write_per_token, last_synced_at \
             FROM pricing"
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let (Ok(model), Some(input_rate), Some(output_rate)) = (
                ModelId::new(r.model_id),
                rate(r.input_per_token),
                rate(r.output_per_token),
            ) else {
                tracing::warn!(key = %r.lookup_key, "skipping invalid pricing row");
                continue;
            };
            out.push(ModelPricing {
                lookup_key: r.lookup_key,
                model,
                provider_id: r.provider_id,
                input_rate,
                output_rate,
                cache_read_rate: r.cache_read_per_token.and_then(rate),
                cache_write_rate: r.cache_write_per_token.and_then(rate),
                last_synced: r.last_synced_at,
            });
        }
        Ok(out)
    }

    async fn upsert_many(&self, rows: &[ModelPricing]) -> Result<usize, ProxyError> {
        if rows.is_empty() {
            return Ok(0);
        }
        // One statement may not touch a key twice; keep the last row per key.
        let mut last: std::collections::HashMap<&str, &ModelPricing> =
            std::collections::HashMap::with_capacity(rows.len());
        for r in rows {
            last.insert(r.lookup_key.as_str(), r);
        }
        let rows: Vec<&ModelPricing> = last.into_values().collect();
        let keys: Vec<String> = rows.iter().map(|r| r.lookup_key.clone()).collect();
        let models: Vec<String> = rows.iter().map(|r| r.model.as_str().to_string()).collect();
        let providers: Vec<String> = rows.iter().map(|r| r.provider_id.clone()).collect();
        let inputs: Vec<f64> = rows.iter().map(|r| r.input_rate.value()).collect();
        let outputs: Vec<f64> = rows.iter().map(|r| r.output_rate.value()).collect();
        let cache_reads: Vec<Option<f64>> = rows
            .iter()
            .map(|r| r.cache_read_rate.map(|v| v.value()))
            .collect();
        let cache_writes: Vec<Option<f64>> = rows
            .iter()
            .map(|r| r.cache_write_rate.map(|v| v.value()))
            .collect();
        let synced: Vec<NaiveDate> = rows.iter().map(|r| r.last_synced).collect();

        let done = sqlx::query!(
            r#"INSERT INTO pricing
                   (lookup_key, model_id, provider_id, input_per_token, output_per_token,
                    cache_read_per_token, cache_write_per_token, last_synced_at)
               SELECT * FROM UNNEST(
                   $1::text[], $2::text[], $3::text[], $4::float8[], $5::float8[],
                   $6::float8[], $7::float8[], $8::date[])
               ON CONFLICT (lookup_key) DO UPDATE SET
                   model_id = EXCLUDED.model_id,
                   provider_id = EXCLUDED.provider_id,
                   input_per_token = EXCLUDED.input_per_token,
                   output_per_token = EXCLUDED.output_per_token,
                   cache_read_per_token = EXCLUDED.cache_read_per_token,
                   cache_write_per_token = EXCLUDED.cache_write_per_token,
                   last_synced_at = EXCLUDED.last_synced_at"#,
            &keys,
            &models,
            &providers,
            &inputs,
            &outputs,
            &cache_reads as &[Option<f64>],
            &cache_writes as &[Option<f64>],
            &synced,
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() as usize)
    }

    async fn last_sync(&self) -> Result<Option<NaiveDate>, ProxyError> {
        let d = sqlx::query_scalar!("SELECT MAX(last_synced_at) FROM pricing")
            .fetch_one(&self.pool)
            .await?;
        Ok(d)
    }
}
