#![cfg(feature = "pg-tests")]
//! `PgRequestLog` against a real Postgres (`mise run test:pg`). Ported from
//! the SQLite request-log tests, plus time-zone bucketing.

use hub::adapters::storage::pg::request_log::PgRequestLog;
use hub::application::ports::{RequestLogReadPort, RequestLogWriter};
use hub::domain::{RequestStart, RequestUsage};
use sqlx::PgPool;

fn repo(pool: &PgPool) -> PgRequestLog {
    PgRequestLog::new(pool.clone(), "UTC".to_string())
}

fn start(id: &str, provider: &str, model: &str, started_at: i64) -> RequestStart {
    RequestStart {
        id: id.into(),
        user_id: None,
        api_key_id: None,
        provider: provider.into(),
        model: model.into(),
        started_at,
    }
}

#[allow(clippy::too_many_arguments)]
async fn seed_completed(
    pool: &PgPool,
    id: &str,
    started_at_ms: i64,
    provider: &str,
    model: &str,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_creation: i64,
    cost: f64,
) {
    sqlx::query(
        "INSERT INTO requests (id, provider, model, status, started_at, finished_at, \
             input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, cost_usd) \
         VALUES ($1, $2, $3, 'completed', to_timestamp($4::float8 / 1000), \
             to_timestamp($4::float8 / 1000), $5, $6, $7, $8, $9::float8)",
    )
    .bind(id)
    .bind(provider)
    .bind(model)
    .bind(started_at_ms)
    .bind(input)
    .bind(output)
    .bind(cache_read)
    .bind(cache_creation)
    .bind(cost)
    .execute(pool)
    .await
    .unwrap();
}

async fn seed_status(pool: &PgPool, id: &str, started_at_ms: i64, status: &str) {
    sqlx::query(
        "INSERT INTO requests (id, provider, model, status, started_at) \
         VALUES ($1, 'anthropic', 'claude-opus-4-5', $2, to_timestamp($3::float8 / 1000))",
    )
    .bind(id)
    .bind(status)
    .bind(started_at_ms)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn insert_started_creates_row_with_status_started(pool: PgPool) {
    let r = repo(&pool);
    r.insert_started(&start(
        "req-1",
        "anthropic",
        "claude-3-5-sonnet-20241022",
        1_700_000_000_000,
    ))
    .await
    .unwrap();

    let (status, model): (String, String) =
        sqlx::query_as("SELECT status, model FROM requests WHERE id = 'req-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "started");
    assert_eq!(model, "claude-3-5-sonnet-20241022");
    let rows = r.recent(10, 0, &Default::default()).await.unwrap();
    assert_eq!(rows[0].started_at_ms, 1_700_000_000_000);
}

#[sqlx::test(migrations = "./migrations")]
async fn complete_updates_status_and_tokens(pool: PgPool) {
    let r = repo(&pool);
    r.insert_started(&start("req-2", "anthropic", "m", 1))
        .await
        .unwrap();
    r.complete(
        "req-2",
        2,
        &RequestUsage {
            input_tokens: Some(10),
            output_tokens: Some(20),
            cache_read_tokens: Some(0),
            cache_creation_tokens: Some(0),
            cost_usd: Some(0.0123),
            translation_direction: None,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let row = r
        .recent(10, 0, &Default::default())
        .await
        .unwrap()
        .into_iter()
        .find(|x| x.id == "req-2")
        .unwrap();
    assert_eq!(row.status, "completed");
    assert_eq!(row.input_tokens, Some(10));
    assert_eq!(row.output_tokens, Some(20));
    assert_eq!(row.finished_at_ms, Some(2));
    assert!((row.cost_usd.unwrap() - 0.0123).abs() < 1e-9);
}

#[sqlx::test(migrations = "./migrations")]
async fn complete_writes_provider_and_upstream_model(pool: PgPool) {
    let r = repo(&pool);
    for id in ["attr-1", "attr-2"] {
        r.insert_started(&start(id, "router", "smart", 1))
            .await
            .unwrap();
    }
    r.complete(
        "attr-1",
        2,
        &RequestUsage {
            provider: Some("zai".into()),
            upstream_model: Some("glm-5".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    r.fail("attr-2", 2, "boom", &RequestUsage::default())
        .await
        .unwrap();

    let rows = r.recent(10, 0, &Default::default()).await.unwrap();
    let get = |id: &str| rows.iter().find(|x| x.id == id).unwrap();
    assert_eq!(get("attr-1").provider, "zai");
    assert_eq!(get("attr-1").model, "smart");
    assert_eq!(get("attr-1").upstream_model.as_deref(), Some("glm-5"));
    assert_eq!(
        get("attr-2").provider,
        "router",
        "an unknown provider keeps the started value"
    );
    assert_eq!(get("attr-2").upstream_model, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn fail_records_error_message_and_partial_usage(pool: PgPool) {
    let r = repo(&pool);
    r.insert_started(&start("req-3", "anthropic", "m", 1))
        .await
        .unwrap();
    r.fail(
        "req-3",
        5,
        "client disconnected",
        &RequestUsage {
            input_tokens: Some(10),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let row = r.recent(1, 0, &Default::default()).await.unwrap().remove(0);
    assert_eq!(row.status, "errored");
    assert_eq!(row.error_message.as_deref(), Some("client disconnected"));
    assert_eq!(row.input_tokens, Some(10));
    assert_eq!(row.output_tokens, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn sweep_stale_errors_old_started_rows_only(pool: PgPool) {
    let r = repo(&pool);
    r.insert_started(&start("old", "anthropic", "m", 1_000))
        .await
        .unwrap();
    r.insert_started(&start("new", "anthropic", "m", 9_000))
        .await
        .unwrap();
    assert_eq!(r.sweep_stale(5_000).await.unwrap(), 1);
    let counts = r.count_by_status().await.unwrap();
    assert_eq!(counts.get("errored"), Some(&1));
    assert_eq!(counts.get("started"), Some(&1));
}

#[sqlx::test(migrations = "./migrations")]
async fn counts_group_by_provider_and_total(pool: PgPool) {
    seed_completed(&pool, "a", 1_000, "anthropic", "m", 1, 1, 0, 0, 0.0).await;
    seed_completed(&pool, "b", 1_000, "zai", "m", 1, 1, 0, 0, 0.0).await;
    seed_completed(&pool, "c", 1_000, "zai", "m", 1, 1, 0, 0, 0.0).await;
    let r = repo(&pool);
    assert_eq!(r.total_count().await.unwrap(), 3);
    let by = r.count_by_provider().await.unwrap();
    assert_eq!(by.get("zai"), Some(&2));
    assert_eq!(by.get("anthropic"), Some(&1));
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_empty_db_returns_empty_arrays(pool: PgPool) {
    let summary = repo(&pool)
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();
    assert_eq!(summary.from_ms, 0);
    assert_eq!(summary.to_ms, i64::MAX);
    assert!(summary.daily.is_empty());
    assert!(summary.models.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_single_completed_row_aggregates_into_one_daily_and_one_model(pool: PgPool) {
    seed_completed(
        &pool,
        "req-1",
        1_730_000_000_000,
        "anthropic",
        "claude-opus-4-5",
        1_000,
        200,
        5_000,
        0,
        0.42,
    )
    .await;
    let summary = repo(&pool)
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();

    assert_eq!(summary.daily.len(), 1, "expected one daily bucket");
    let d = &summary.daily[0];
    assert_eq!(d.date, "2024-10-27");
    assert_eq!(d.requests, 1);
    assert_eq!(d.input_tokens, 1_000);
    assert_eq!(d.output_tokens, 200);
    assert_eq!(d.cache_read_tokens, 5_000);
    assert_eq!(d.cache_creation_tokens, 0);
    assert!((d.cost_usd - 0.42).abs() < 1e-9);

    assert_eq!(summary.models.len(), 1);
    let m = &summary.models[0];
    assert_eq!(m.model, "claude-opus-4-5");
    assert_eq!(m.provider, "anthropic");
    assert_eq!(m.requests, 1);
    assert!((m.cost_usd - 0.42).abs() < 1e-9);
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_buckets_days_in_configured_zone(pool: PgPool) {
    // 2026-03-01T23:30:00Z
    seed_completed(
        &pool,
        "late",
        1_772_407_800_000,
        "anthropic",
        "m",
        1,
        1,
        0,
        0,
        0.1,
    )
    .await;

    let utc = PgRequestLog::new(pool.clone(), "UTC".into())
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();
    assert_eq!(utc.daily[0].date, "2026-03-01");

    let hcm = PgRequestLog::new(pool.clone(), "Asia/Ho_Chi_Minh".into())
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();
    assert_eq!(hcm.daily[0].date, "2026-03-02");
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_excludes_errored_and_started_rows(pool: PgPool) {
    seed_status(&pool, "s1", 1_730_000_000_000, "started").await;
    seed_status(&pool, "e1", 1_730_000_000_000, "errored").await;
    seed_completed(
        &pool,
        "c1",
        1_730_000_000_000,
        "anthropic",
        "claude-opus-4-5",
        100,
        50,
        0,
        0,
        0.10,
    )
    .await;
    let summary = repo(&pool)
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();
    assert_eq!(summary.daily.len(), 1);
    assert_eq!(
        summary.daily[0].requests, 1,
        "only the completed row should count"
    );
    assert_eq!(summary.models.len(), 1);
    assert_eq!(summary.models[0].requests, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_excludes_rows_outside_range(pool: PgPool) {
    for (id, at) in [
        ("before", 1_000),
        ("in-1", 2_000),
        ("in-2", 3_000),
        ("after", 4_000),
    ] {
        seed_completed(&pool, id, at, "anthropic", "m", 1, 1, 0, 0, 0.01).await;
    }
    let summary = repo(&pool)
        .summarize(2_000, 3_000, &Default::default())
        .await
        .unwrap();
    let total: u64 = summary.daily.iter().map(|d| d.requests).sum();
    assert_eq!(total, 2, "boundaries inclusive, outside excluded");
    assert_eq!(summary.models[0].requests, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn summarize_orders_models_by_cost_desc(pool: PgPool) {
    seed_completed(&pool, "a1", 1_000, "anthropic", "low", 1, 1, 0, 0, 0.10).await;
    seed_completed(&pool, "a2", 1_000, "anthropic", "high", 1, 1, 0, 0, 5.00).await;
    seed_completed(&pool, "a3", 1_000, "anthropic", "mid", 1, 1, 0, 0, 1.00).await;
    let summary = repo(&pool)
        .summarize(0, i64::MAX, &Default::default())
        .await
        .unwrap();
    let names: Vec<_> = summary.models.iter().map(|m| m.model.clone()).collect();
    assert_eq!(names, vec!["high", "mid", "low"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn count_translations_aggregates_by_direction_and_status(pool: PgPool) {
    for (id, status, dir) in [
        ("t1", "completed", Some("anthropic→openai")),
        ("t2", "errored", Some("anthropic→openai")),
        ("t3", "completed", Some("openai→anthropic")),
        ("t4", "completed", None),
    ] {
        sqlx::query(
            "INSERT INTO requests (id, provider, model, status, started_at, translation_direction) \
             VALUES ($1, 'anthropic', 'm', $2, now(), $3)",
        )
        .bind(id)
        .bind(status)
        .bind(dir)
        .execute(&pool)
        .await
        .unwrap();
    }
    let counts = repo(&pool).count_translations().await.unwrap();
    assert_eq!(counts.completed, 2);
    assert_eq!(counts.failed, 1);
    assert_eq!(counts.by_direction.get("anthropic→openai"), Some(&2));
    assert_eq!(counts.by_direction.get("openai→anthropic"), Some(&1));
}

#[sqlx::test(migrations = "./migrations")]
async fn quota_seed_returns_only_completed_rows_after_cutoff(pool: PgPool) {
    seed_completed(&pool, "before", 1_000, "anthropic", "m", 10, 20, 0, 0, 0.01).await;
    seed_completed(
        &pool,
        "after-ok",
        10_000,
        "anthropic",
        "m",
        50,
        60,
        0,
        0,
        0.05,
    )
    .await;
    seed_status(&pool, "after-err", 10_000, "errored").await;
    seed_status(&pool, "after-started", 10_000, "started").await;

    let rows = repo(&pool).quota_seed(5_000).await.unwrap();
    assert_eq!(
        rows.len(),
        1,
        "only the completed-after-cutoff row should appear"
    );
    assert_eq!(rows[0].provider, "anthropic");
    assert_eq!(rows[0].started_at_ms, 10_000);
    assert_eq!(rows[0].input_tokens, Some(50));
    assert_eq!(rows[0].output_tokens, Some(60));
}

#[sqlx::test(migrations = "./migrations")]
async fn model_breakdown_and_monthly_cost(pool: PgPool) {
    let now = chrono::Utc::now().timestamp_millis();
    seed_completed(&pool, "x1", now - 1_000, "zai", "glm-5", 10, 5, 0, 0, 1.5).await;
    seed_completed(&pool, "x2", now - 2_000, "zai", "glm-5", 1, 1, 0, 0, 0.5).await;
    seed_completed(&pool, "x3", now - 3_000, "zai", "glm-4", 100, 0, 0, 0, 0.25).await;
    seed_completed(&pool, "y1", now - 1_000, "anthropic", "m", 1, 1, 0, 0, 9.0).await;
    let r = repo(&pool);

    let rows = r.model_breakdown("zai", 0, now).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].model, "glm-4", "ordered by tokens desc");
    assert_eq!(rows[0].tokens, 100);
    assert_eq!(rows[1].calls, 2);
    assert!((rows[1].cost_usd - 2.0).abs() < 1e-9);

    assert!((r.monthly_cost("zai").await.unwrap() - 2.25).abs() < 1e-9);
}

#[sqlx::test(migrations = "./migrations")]
async fn nul_bytes_in_text_are_stored_replaced(pool: PgPool) {
    // Postgres text cannot hold NUL; an upstream error body or a client's
    // model name may contain one, and the row must still be written.
    let r = repo(&pool);
    r.insert_started(&start("nul-1", "zai", "glm\0x", 1_000))
        .await
        .unwrap();
    r.fail("nul-1", 2_000, "bad\0byte", &RequestUsage::default())
        .await
        .unwrap();

    let rows = r.recent(10, 0, &Default::default()).await.unwrap();
    assert_eq!(rows[0].model, "glm\u{FFFD}x");
    assert_eq!(rows[0].error_message.as_deref(), Some("bad\u{FFFD}byte"));
}

#[sqlx::test(migrations = "./migrations")]
async fn recent_and_summary_filter_by_user_and_key(pool: PgPool) {
    use hub::domain::RequestScope;
    sqlx::raw_sql(
        "INSERT INTO users (id, username, password_hash) VALUES (1, 'a', 'x'), (2, 'b', 'x');
         INSERT INTO api_keys (id, user_id, name, prefix, key_hash)
         VALUES (10, 1, 'k1', 'p1', 'h1'), (11, 1, 'k2', 'p2', 'h2'), (20, 2, 'k3', 'p3', 'h3')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (id, user, key) in [("r1", 1, 10), ("r2", 1, 11), ("r3", 2, 20)] {
        sqlx::query(
            "INSERT INTO requests (id, user_id, api_key_id, provider, model, status, started_at,
                 finished_at, input_tokens, output_tokens, cost_usd)
             VALUES ($1, $2, $3, 'p', 'm', 'completed', to_timestamp(1000), to_timestamp(1001),
                 10, 1, 0.5)",
        )
        .bind(id)
        .bind(user as i64)
        .bind(key as i64)
        .execute(&pool)
        .await
        .unwrap();
    }
    let r = repo(&pool);
    let ids = |rows: Vec<hub::domain::RequestRow>| {
        let mut v: Vec<String> = rows.into_iter().map(|r| r.id).collect();
        v.sort();
        v
    };
    let all = RequestScope::default();
    let alice = RequestScope {
        user_id: Some(1),
        api_key_id: None,
    };
    let key = RequestScope {
        user_id: Some(1),
        api_key_id: Some(11),
    };
    assert_eq!(
        ids(r.recent(10, 0, &all).await.unwrap()),
        ["r1", "r2", "r3"]
    );
    assert_eq!(ids(r.recent(10, 0, &alice).await.unwrap()), ["r1", "r2"]);
    assert_eq!(ids(r.recent(10, 0, &key).await.unwrap()), ["r2"]);
    assert_eq!(r.count_in(&alice).await.unwrap(), 2);
    assert_eq!(r.count_in(&key).await.unwrap(), 1);
    let s = r.summarize(0, i64::MAX, &alice).await.unwrap();
    assert_eq!(s.daily.iter().map(|d| d.requests).sum::<u64>(), 2);
    assert_eq!(s.models.iter().map(|m| m.requests).sum::<u64>(), 2);
    let s = r.summarize(0, i64::MAX, &key).await.unwrap();
    assert_eq!(s.daily.iter().map(|d| d.requests).sum::<u64>(), 1);
}
