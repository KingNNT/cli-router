#![cfg(feature = "pg-tests")]
//! `llm-hub import-sqlite` against a real Postgres (`mise run test:pg`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use hub::adapters::import_sqlite::{ImportError, ImportSummary, import_sqlite};
use hub::adapters::storage::pg::config::PgConfigRepository;
use hub::adapters::storage::secrets::SecretBox;
use hub::application::ports::ConfigRepository;
use hub::config::{AuthConfig, RoutingStrategy};
use sqlx::PgPool;

const PROXY_V18: &str = include_str!("fixtures/sqlite_v18.sql");

fn secrets() -> Arc<SecretBox> {
    let key = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
    Arc::new(SecretBox::from_base64(&key).unwrap())
}

/// A scratch file path, removed when dropped.
struct TempDb(PathBuf);

impl TempDb {
    fn new(tag: &str) -> Self {
        Self(std::env::temp_dir().join(format!("llm-hub-{tag}-{}.db", uuid::Uuid::new_v4())))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn proxy_db(user_version: i32) -> TempDb {
    let db = TempDb::new("proxy");
    let conn = rusqlite::Connection::open(db.path()).unwrap();
    conn.execute_batch(PROXY_V18).unwrap();
    conn.pragma_update(None, "user_version", user_version)
        .unwrap();
    db
}

/// A pricing.db with the `data-shape.md` schema: two keys for one model.
fn pricing_db() -> TempDb {
    let db = TempDb::new("pricing");
    let conn = rusqlite::Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "CREATE TABLE pricing (
           lookup_key TEXT PRIMARY KEY, model_id TEXT NOT NULL, provider_id TEXT NOT NULL,
           input_per_token REAL NOT NULL, output_per_token REAL NOT NULL,
           cache_read_per_token REAL, cache_write_per_token REAL,
           last_synced_at INTEGER NOT NULL);
         INSERT INTO pricing VALUES
           ('claude-opus-4', 'claude-opus-4', 'anthropic', 0.000015, 0.000075, 0.0000015, NULL, 20440),
           ('anthropic/claude-opus-4', 'claude-opus-4', 'anthropic', 0.000015, 0.000075, 0.0000015, NULL, 20440);",
    )
    .unwrap();
    db
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn imports_config_requests_and_pricing(pool: PgPool) {
    let proxy = proxy_db(18);
    let pricing = pricing_db();

    let summary = import_sqlite(&pool, secrets(), proxy.path(), Some(pricing.path()))
        .await
        .unwrap();

    assert_eq!(
        summary,
        ImportSummary {
            credentials: 4,
            models: 2,
            quota_rules: 1,
            requests: 3,
            pricing: 2,
        }
    );

    let config = PgConfigRepository::new(pool.clone(), secrets())
        .load()
        .await
        .unwrap();
    assert_eq!(config.port, 8787);
    assert!(!config.affinity.enabled);
    assert_eq!(config.affinity.headers, vec!["x-session-id".to_string()]);
    assert_eq!(config.router.num_retries, 2);
    assert_eq!(config.router.request_timeout_secs, Some(90));
    let names: Vec<&str> = config.credentials.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["zai", "codex", "claude", "legacy"]);
    assert!(matches!(
        &config.credentials[0].auth,
        AuthConfig::ApiKey { value } if value == "sk-zai-secret"
    ));
    assert!(matches!(
        &config.credentials[2].auth,
        AuthConfig::AnthropicOAuth { access_token, refresh_token, expires_at_ms: 1_767_225_600_000 }
            if access_token == "at-1" && refresh_token == "rt-1"
    ));
    assert_eq!(config.models[1].name, "smart");
    assert_eq!(config.models[1].strategy, RoutingStrategy::RoundRobin);
    assert_eq!(config.models[1].targets.len(), 2);
    assert_eq!(config.quota[0].max_requests, Some(100));
    assert_eq!(config.quota[0].warn_pct, 90);

    // The secret is stored encrypted, not as the plaintext key.
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT auth_api_key FROM credentials WHERE name = 'zai'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!sealed.windows(13).any(|w| w == b"sk-zai-secret"));

    let (started_ms, user_id, cost): (i64, Option<i64>, Option<f64>) = sqlx::query_as(
        "SELECT (extract(epoch FROM started_at) * 1000)::bigint, user_id, cost_usd::float8
         FROM requests WHERE id = 'r1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(started_ms, 1_766_000_000_123);
    assert_eq!(user_id, None);
    assert_eq!(cost, Some(0.0125));
    let upstream: Option<String> =
        sqlx::query_scalar("SELECT upstream_model FROM requests WHERE id = 'r2'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(upstream.as_deref(), Some("claude-opus-4"));
    let error: Option<String> =
        sqlx::query_scalar("SELECT error_message FROM requests WHERE id = 'r2'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(error.as_deref(), Some("upstream\u{FFFD}garbage"));

    let synced: chrono::NaiveDate = sqlx::query_scalar(
        "SELECT last_synced_at FROM pricing WHERE lookup_key = 'anthropic/claude-opus-4'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        synced,
        chrono::NaiveDate::from_ymd_opt(2025, 12, 18).unwrap()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn imports_without_a_pricing_db(pool: PgPool) {
    let proxy = proxy_db(18);
    let summary = import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap();
    assert_eq!(summary.pricing, 0);
    assert_eq!(summary.requests, 3);
}

#[sqlx::test(migrations = "./migrations")]
async fn refuses_when_target_not_empty(pool: PgPool) {
    sqlx::query("INSERT INTO settings (key, value) VALUES ('port', '9000')")
        .execute(&pool)
        .await
        .unwrap();
    let proxy = proxy_db(18);

    let err = import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap_err();

    assert!(
        matches!(err, ImportError::NotEmpty(ref t) if t == "settings"),
        "{err:?}"
    );
    assert_eq!(count(&pool, "requests").await, 0);
    assert_eq!(count(&pool, "credentials").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn refuses_old_schema_version(pool: PgPool) {
    let proxy = proxy_db(17);

    let err = import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap_err();

    assert!(
        matches!(err, ImportError::WrongSchemaVersion(17)),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .contains("upgrade it with the cli-router release first")
    );
    assert_eq!(count(&pool, "settings").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn codex_auto_becomes_openai_oauth(pool: PgPool) {
    let proxy = proxy_db(18);
    import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap();

    let config = PgConfigRepository::new(pool.clone(), secrets())
        .load()
        .await
        .unwrap();
    let codex = config
        .credentials
        .iter()
        .find(|c| c.name == "codex")
        .unwrap();
    assert!(matches!(
        &codex.auth,
        AuthConfig::OpenAiOAuth { access_token, refresh_token, expires_at_ms: 0 }
            if access_token.is_empty() && refresh_token.is_empty()
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn passthrough_becomes_openai_oauth(pool: PgPool) {
    let proxy = proxy_db(18);
    import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap();

    let config = PgConfigRepository::new(pool.clone(), secrets())
        .load()
        .await
        .unwrap();
    let legacy = config
        .credentials
        .iter()
        .find(|c| c.name == "legacy")
        .unwrap();
    assert!(matches!(
        &legacy.auth,
        AuthConfig::OpenAiOAuth { access_token, refresh_token, expires_at_ms: 0 }
            if access_token.is_empty() && refresh_token.is_empty()
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn leaves_the_sqlite_file_unchanged(pool: PgPool) {
    let proxy = proxy_db(18);
    let before = std::fs::read(proxy.path()).unwrap();
    import_sqlite(&pool, secrets(), proxy.path(), None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(proxy.path()).unwrap(), before);
}
