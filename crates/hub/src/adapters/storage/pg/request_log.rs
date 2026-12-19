//! `PgRequestLog` — the request log in Postgres.
//!
//! Timestamps cross the port as epoch milliseconds and are stored as
//! `timestamptz`; `cost_usd` is `numeric` and read back as `float8`. Day
//! buckets use the zone given at construction, not the server's.

use std::collections::BTreeMap;

use async_trait::async_trait;

use super::{pg_text, pg_text_opt};
use sqlx::PgPool;

use crate::application::errors::ProxyError;
use crate::application::ports::{
    ModelBreakdownRow, QuotaSeedRow, RequestLogReadPort, RequestLogWriter, TranslationCounts,
};
use crate::domain::{
    DailyTotal, ModelTotal, RequestRow, RequestScope, RequestStart, RequestUsage, UsageSummary,
};

pub struct PgRequestLog {
    pool: PgPool,
    time_zone: String,
}

impl PgRequestLog {
    /// `time_zone` is an IANA name such as `Asia/Ho_Chi_Minh`.
    pub fn new(pool: PgPool, time_zone: String) -> Self {
        Self { pool, time_zone }
    }
}

fn tokens(v: Option<u64>) -> Option<i64> {
    v.map(|n| i64::try_from(n).unwrap_or(i64::MAX))
}

/// Epoch ms as the `float8` that `to_timestamp($n / 1000)` takes, clamped to
/// years 1..=9999 so open-ended ranges like `i64::MAX` stay in range.
fn ms(v: i64) -> f64 {
    v.clamp(-62_135_596_800_000, 253_402_300_799_999) as f64
}

fn count(n: i64) -> u64 {
    n.max(0) as u64
}

#[async_trait]
impl RequestLogWriter for PgRequestLog {
    async fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
        let provider = pg_text(&start.provider);
        let model = pg_text(&start.model);
        sqlx::query!(
            "INSERT INTO requests (id, user_id, api_key_id, provider, model, status, started_at) \
             VALUES ($1, $2, $3, $4, $5, 'started', to_timestamp($6::float8 / 1000))",
            start.id,
            start.user_id,
            start.api_key_id,
            provider.as_ref(),
            model.as_ref(),
            ms(start.started_at),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn complete(
        &self,
        id: &str,
        finished_at: i64,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        let direction = pg_text_opt(usage.translation_direction.as_deref());
        let provider = pg_text_opt(usage.provider.as_deref());
        let upstream_model = pg_text_opt(usage.upstream_model.as_deref());
        sqlx::query!(
            "UPDATE requests SET \
                status = 'completed', \
                finished_at = to_timestamp($2::float8 / 1000), \
                input_tokens = $3, \
                output_tokens = $4, \
                cache_read_tokens = $5, \
                cache_creation_tokens = $6, \
                cost_usd = $7::float8, \
                translation_direction = $8, \
                provider = COALESCE($9, provider), \
                upstream_model = $10 \
             WHERE id = $1",
            id,
            ms(finished_at),
            tokens(usage.input_tokens),
            tokens(usage.output_tokens),
            tokens(usage.cache_read_tokens),
            tokens(usage.cache_creation_tokens),
            usage.cost_usd,
            direction.as_deref(),
            provider.as_deref(),
            upstream_model.as_deref(),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        let error_message = pg_text(error_message);
        let provider = pg_text_opt(usage.provider.as_deref());
        let upstream_model = pg_text_opt(usage.upstream_model.as_deref());
        sqlx::query!(
            "UPDATE requests SET \
                status = 'errored', \
                finished_at = to_timestamp($2::float8 / 1000), \
                error_message = $3, \
                input_tokens = $4, \
                output_tokens = $5, \
                cache_read_tokens = $6, \
                cache_creation_tokens = $7, \
                cost_usd = $8::float8, \
                provider = COALESCE($9, provider), \
                upstream_model = $10 \
             WHERE id = $1",
            id,
            ms(finished_at),
            error_message.as_ref(),
            tokens(usage.input_tokens),
            tokens(usage.output_tokens),
            tokens(usage.cache_read_tokens),
            tokens(usage.cache_creation_tokens),
            usage.cost_usd,
            provider.as_deref(),
            upstream_model.as_deref(),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError> {
        let done = sqlx::query!(
            "UPDATE requests \
             SET status = 'errored', \
                 finished_at = now(), \
                 error_message = 'request timed out (stale sweeper)' \
             WHERE status = 'started' \
               AND started_at < to_timestamp($1::float8 / 1000)",
            ms(cutoff_ms),
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected())
    }
}

#[async_trait]
impl RequestLogReadPort for PgRequestLog {
    async fn total_count(&self) -> Result<u64, ProxyError> {
        let n = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!" FROM requests"#)
            .fetch_one(&self.pool)
            .await?;
        Ok(count(n))
    }

    async fn count_by_provider(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
        let rows =
            sqlx::query!(r#"SELECT provider, COUNT(*) AS "n!" FROM requests GROUP BY provider"#)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|r| (r.provider, count(r.n))).collect())
    }

    async fn count_by_status(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
        let rows = sqlx::query!(r#"SELECT status, COUNT(*) AS "n!" FROM requests GROUP BY status"#)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|r| (r.status, count(r.n))).collect())
    }

    async fn count_in(&self, scope: &RequestScope) -> Result<u64, ProxyError> {
        let n = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!" FROM requests
               WHERE ($1::int8 IS NULL OR user_id = $1)
                 AND ($2::int8 IS NULL OR api_key_id = $2)"#,
            scope.user_id,
            scope.api_key_id,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(count(n))
    }

    async fn recent(
        &self,
        limit: u32,
        offset: u32,
        scope: &RequestScope,
    ) -> Result<Vec<RequestRow>, ProxyError> {
        let rows = sqlx::query!(
            r#"SELECT id, user_id, api_key_id, provider, model, status, error_message,
                      translation_direction, upstream_model,
                      input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                      (extract(epoch from started_at) * 1000)::bigint AS "started_at_ms!",
                      (extract(epoch from finished_at) * 1000)::bigint AS finished_at_ms,
                      cost_usd::float8 AS cost_usd
               FROM requests
               WHERE ($3::int8 IS NULL OR user_id = $3)
                 AND ($4::int8 IS NULL OR api_key_id = $4)
               ORDER BY started_at DESC
               LIMIT $1 OFFSET $2"#,
            i64::from(limit),
            i64::from(offset),
            scope.user_id,
            scope.api_key_id,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| RequestRow {
                id: r.id,
                user_id: r.user_id,
                api_key_id: r.api_key_id,
                started_at_ms: r.started_at_ms,
                finished_at_ms: r.finished_at_ms,
                provider: r.provider,
                model: r.model,
                status: r.status,
                input_tokens: r.input_tokens,
                output_tokens: r.output_tokens,
                cache_read_tokens: r.cache_read_tokens,
                cache_creation_tokens: r.cache_creation_tokens,
                cost_usd: r.cost_usd,
                error_message: r.error_message,
                translation_direction: r.translation_direction,
                upstream_model: r.upstream_model,
            })
            .collect())
    }

    async fn summarize(
        &self,
        from_ms: i64,
        to_ms: i64,
        scope: &RequestScope,
    ) -> Result<UsageSummary, ProxyError> {
        let (from, to) = (ms(from_ms), ms(to_ms));
        let daily = sqlx::query!(
            r#"SELECT
                   to_char((started_at AT TIME ZONE $3)::date, 'YYYY-MM-DD') AS "d!",
                   COUNT(*)                                       AS "reqs!",
                   COALESCE(SUM(input_tokens), 0)::bigint          AS "input_tokens!",
                   COALESCE(SUM(output_tokens), 0)::bigint         AS "output_tokens!",
                   COALESCE(SUM(cache_read_tokens), 0)::bigint     AS "cache_read_tokens!",
                   COALESCE(SUM(cache_creation_tokens), 0)::bigint AS "cache_creation_tokens!",
                   COALESCE(SUM(cost_usd), 0)::float8              AS "cost_usd!"
               FROM requests
               WHERE status = 'completed'
                 AND started_at BETWEEN to_timestamp($1::float8 / 1000)
                                    AND to_timestamp($2::float8 / 1000)
                 AND ($4::int8 IS NULL OR user_id = $4)
                 AND ($5::int8 IS NULL OR api_key_id = $5)
               GROUP BY 1
               ORDER BY 1 ASC"#,
            from,
            to,
            self.time_zone,
            scope.user_id,
            scope.api_key_id,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| DailyTotal {
            date: r.d,
            requests: count(r.reqs),
            input_tokens: count(r.input_tokens),
            output_tokens: count(r.output_tokens),
            cache_read_tokens: count(r.cache_read_tokens),
            cache_creation_tokens: count(r.cache_creation_tokens),
            cost_usd: r.cost_usd,
        })
        .collect();

        let models = sqlx::query!(
            r#"SELECT
                   model,
                   provider,
                   COUNT(*)                                       AS "reqs!",
                   COALESCE(SUM(input_tokens), 0)::bigint          AS "input_tokens!",
                   COALESCE(SUM(output_tokens), 0)::bigint         AS "output_tokens!",
                   COALESCE(SUM(cache_read_tokens), 0)::bigint     AS "cache_read_tokens!",
                   COALESCE(SUM(cache_creation_tokens), 0)::bigint AS "cache_creation_tokens!",
                   COALESCE(SUM(cost_usd), 0)::float8              AS "cost_usd!"
               FROM requests
               WHERE status = 'completed'
                 AND started_at BETWEEN to_timestamp($1::float8 / 1000)
                                    AND to_timestamp($2::float8 / 1000)
                 AND ($3::int8 IS NULL OR user_id = $3)
                 AND ($4::int8 IS NULL OR api_key_id = $4)
               GROUP BY model, provider
               ORDER BY 8 DESC, model ASC"#,
            from,
            to,
            scope.user_id,
            scope.api_key_id,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| ModelTotal {
            model: r.model,
            provider: r.provider,
            requests: count(r.reqs),
            input_tokens: count(r.input_tokens),
            output_tokens: count(r.output_tokens),
            cache_read_tokens: count(r.cache_read_tokens),
            cache_creation_tokens: count(r.cache_creation_tokens),
            cost_usd: r.cost_usd,
        })
        .collect();

        Ok(UsageSummary {
            from_ms,
            to_ms,
            daily,
            models,
        })
    }

    async fn quota_seed(&self, cutoff_ms: i64) -> Result<Vec<QuotaSeedRow>, ProxyError> {
        let rows = sqlx::query!(
            r#"SELECT provider,
                      (extract(epoch from started_at) * 1000)::bigint AS "started_at_ms!",
                      input_tokens, output_tokens
               FROM requests
               WHERE started_at > to_timestamp($1::float8 / 1000) AND status = 'completed'"#,
            ms(cutoff_ms),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| QuotaSeedRow {
                provider: r.provider,
                started_at_ms: r.started_at_ms,
                input_tokens: r.input_tokens.map(count),
                output_tokens: r.output_tokens.map(count),
            })
            .collect())
    }

    async fn count_translations(&self) -> Result<TranslationCounts, ProxyError> {
        let rows = sqlx::query!(
            r#"SELECT translation_direction AS "dir!", status, COUNT(*) AS "n!"
               FROM requests
               WHERE translation_direction IS NOT NULL
               GROUP BY translation_direction, status"#
        )
        .fetch_all(&self.pool)
        .await?;
        let mut counts = TranslationCounts::default();
        for r in rows {
            let n = count(r.n);
            *counts.by_direction.entry(r.dir).or_insert(0) += n;
            match r.status.as_str() {
                "completed" => counts.completed += n,
                "errored" => counts.failed += n,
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
        let rows = sqlx::query!(
            r#"SELECT model,
                      (COALESCE(SUM(input_tokens), 0) + COALESCE(SUM(output_tokens), 0))::bigint
                          AS "tokens!",
                      COUNT(*) AS "calls!",
                      COALESCE(SUM(cost_usd), 0)::float8 AS "cost_usd!"
               FROM requests
               WHERE provider = $1
                 AND started_at BETWEEN to_timestamp($2::float8 / 1000)
                                    AND to_timestamp($3::float8 / 1000)
                 AND status = 'completed'
               GROUP BY model
               ORDER BY 2 DESC"#,
            provider,
            ms(from_ms),
            ms(to_ms),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ModelBreakdownRow {
                model: r.model,
                tokens: count(r.tokens),
                calls: count(r.calls),
                cost_usd: r.cost_usd,
            })
            .collect())
    }

    async fn monthly_cost(&self, provider: &str) -> Result<f64, ProxyError> {
        let cost = sqlx::query_scalar!(
            r#"SELECT COALESCE(SUM(cost_usd), 0)::float8 AS "cost!"
               FROM requests
               WHERE provider = $1
                 AND started_at BETWEEN now() - interval '30 days' AND now()
                 AND status = 'completed'"#,
            provider,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(cost)
    }
}
