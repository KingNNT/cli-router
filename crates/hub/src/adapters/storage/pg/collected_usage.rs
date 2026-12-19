//! `PgCollectedUsage` — collected usage rows in Postgres. Day buckets use the
//! zone given at construction, like `PgRequestLog`.

use std::collections::HashMap;

use async_trait::async_trait;
use sqlx::PgPool;

use super::pg_text;
use crate::adapters::storage::memory_collected_usage::summarize_groups;
use crate::application::errors::ProxyError;
use crate::application::ports::CollectedUsagePort;
use crate::domain::collected_usage::{CollectedRow, CollectedSummary, CollectedTotal};

const CHUNK: usize = 500;

pub struct PgCollectedUsage {
    pool: PgPool,
    time_zone: String,
}

impl PgCollectedUsage {
    /// `time_zone` is an IANA name such as `Asia/Ho_Chi_Minh`.
    pub fn new(pool: PgPool, time_zone: String) -> Self {
        Self { pool, time_zone }
    }
}

fn big(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn count(n: i64) -> u64 {
    n.max(0) as u64
}

/// Epoch ms clamped to years 1..=9999, as `to_timestamp` takes it.
fn ms(v: i64) -> f64 {
    v.clamp(-62_135_596_800_000, 253_402_300_799_999) as f64
}

/// The last row per identity, in first-seen order: one `INSERT … ON
/// CONFLICT` cannot touch the same row twice.
fn last_per_identity(rows: &[CollectedRow]) -> Vec<&CollectedRow> {
    let mut slot: HashMap<(&str, &str, &str), usize> = HashMap::new();
    let mut out: Vec<&CollectedRow> = Vec::new();
    for r in rows {
        let id = (
            r.machine_name.as_str(),
            r.source.as_str(),
            r.source_message_id.as_str(),
        );
        match slot.get(&id) {
            Some(&i) => out[i] = r,
            None => {
                slot.insert(id, out.len());
                out.push(r);
            }
        }
    }
    out
}

#[async_trait]
impl CollectedUsagePort for PgCollectedUsage {
    async fn upsert(
        &self,
        user_id: Option<i64>,
        rows: &[CollectedRow],
    ) -> Result<usize, ProxyError> {
        let rows = last_per_identity(rows);
        let mut tx = self.pool.begin().await?;
        for chunk in rows.chunks(CHUNK) {
            let text = |f: fn(&CollectedRow) -> &str| -> Vec<String> {
                chunk.iter().map(|r| pg_text(f(r)).into_owned()).collect()
            };
            let num = |f: fn(&CollectedRow) -> u64| -> Vec<i64> {
                chunk.iter().map(|r| big(f(r))).collect()
            };
            let source: Vec<String> = chunk.iter().map(|r| r.source.as_str().into()).collect();
            let at: Vec<f64> = chunk.iter().map(|r| ms(r.occurred_at_ms)).collect();
            let source_cost: Vec<Option<f64>> = chunk.iter().map(|r| r.source_cost_usd).collect();
            let cost: Vec<Option<f64>> = chunk.iter().map(|r| r.cost_usd).collect();
            sqlx::query!(
                r#"INSERT INTO collected_usage (
                       user_id, machine_name, source, source_message_id, session_id,
                       project, model, provider, occurred_at, input_tokens,
                       output_tokens, reasoning_tokens, cache_read_tokens,
                       cache_write_tokens, source_cost_usd, cost_usd)
                   SELECT $1, m, s, id, sess, proj, model, prov,
                          to_timestamp(at / 1000), i, o, r, cr, cw, sc, c
                   FROM UNNEST($2::text[], $3::text[], $4::text[], $5::text[],
                               $6::text[], $7::text[], $8::text[], $9::float8[],
                               $10::int8[], $11::int8[], $12::int8[], $13::int8[],
                               $14::int8[], $15::float8[], $16::float8[])
                        AS t(m, s, id, sess, proj, model, prov, at, i, o, r, cr, cw, sc, c)
                   ON CONFLICT (machine_name, source, source_message_id) DO UPDATE SET
                       session_id = EXCLUDED.session_id,
                       project = EXCLUDED.project,
                       model = EXCLUDED.model,
                       provider = EXCLUDED.provider,
                       occurred_at = EXCLUDED.occurred_at,
                       input_tokens = EXCLUDED.input_tokens,
                       output_tokens = EXCLUDED.output_tokens,
                       reasoning_tokens = EXCLUDED.reasoning_tokens,
                       cache_read_tokens = EXCLUDED.cache_read_tokens,
                       cache_write_tokens = EXCLUDED.cache_write_tokens,
                       source_cost_usd = EXCLUDED.source_cost_usd,
                       cost_usd = EXCLUDED.cost_usd,
                       received_at = now()
                   WHERE collected_usage.user_id IS NOT DISTINCT FROM EXCLUDED.user_id"#,
                user_id,
                &text(|r| &r.machine_name),
                &source,
                &text(|r| &r.source_message_id),
                &text(|r| &r.session_id),
                &text(|r| &r.project),
                &text(|r| &r.model),
                &text(|r| &r.provider),
                &at,
                &num(|r| r.input_tokens),
                &num(|r| r.output_tokens),
                &num(|r| r.reasoning_tokens),
                &num(|r| r.cache_read_tokens),
                &num(|r| r.cache_write_tokens),
                &source_cost as &[Option<f64>],
                &cost as &[Option<f64>],
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn summarize(
        &self,
        from_ms: i64,
        to_ms: i64,
        user_id: Option<i64>,
    ) -> Result<CollectedSummary, ProxyError> {
        let groups = sqlx::query!(
            r#"SELECT
                   to_char((occurred_at AT TIME ZONE $3)::date, 'YYYY-MM-DD') AS "day!",
                   model,
                   machine_name || '/' || source                       AS "machine!",
                   COUNT(*)                                             AS "messages!",
                   COALESCE(SUM(input_tokens), 0)::bigint               AS "input!",
                   COALESCE(SUM(output_tokens), 0)::bigint              AS "output!",
                   COALESCE(SUM(reasoning_tokens), 0)::bigint           AS "reasoning!",
                   COALESCE(SUM(cache_read_tokens), 0)::bigint          AS "cache_read!",
                   COALESCE(SUM(cache_write_tokens), 0)::bigint         AS "cache_write!",
                   COALESCE(SUM(COALESCE(cost_usd, source_cost_usd, 0)), 0)::float8 AS "cost!"
               FROM collected_usage
               WHERE occurred_at BETWEEN to_timestamp($1::float8 / 1000)
                                     AND to_timestamp($2::float8 / 1000)
                 AND ($4::int8 IS NULL OR user_id = $4)
               GROUP BY 1, 2, 3"#,
            ms(from_ms),
            ms(to_ms),
            self.time_zone,
            user_id,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|g| {
            let sums = CollectedTotal {
                key: String::new(),
                messages: count(g.messages),
                input_tokens: count(g.input),
                output_tokens: count(g.output),
                reasoning_tokens: count(g.reasoning),
                cache_read_tokens: count(g.cache_read),
                cache_write_tokens: count(g.cache_write),
                cost_usd: g.cost,
            };
            (g.day, g.model, g.machine, sums)
        });
        Ok(summarize_groups(from_ms, to_ms, groups))
    }
}
