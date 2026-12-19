//! `llm-hub import-sqlite`: copy a cli-router `proxy.db` (schema version 18)
//! and optionally its `pricing.db` into an empty Postgres database.
//!
//! Everything is written in one transaction, so a failed import leaves the
//! target empty and can simply be run again. The SQLite files are opened
//! read-only and never changed.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use sqlx::PgPool;

use crate::adapters::storage::config_columns::{
    columns_to_auth, parse_format_mode, parse_kind, parse_strategy, parse_thinking_mode,
};
use crate::adapters::storage::pg::config::PgConfigRepository;
use crate::adapters::storage::pg::pg_text;
use crate::adapters::storage::secrets::SecretBox;
use crate::config::{
    AffinityConfig, AuthConfig, Config, ConfigError, CredentialConfig, ModelEntry, ModelTarget,
    ProviderMode, QuotaRule, RouterSettings,
};

/// The only `proxy.db` schema version the importer reads.
pub const SQLITE_SCHEMA_VERSION: i32 = 18;

/// Target tables that must be empty, in the order they are checked.
const TARGET_TABLES: [&str; 6] = [
    "settings",
    "credentials",
    "models",
    "quota_rules",
    "requests",
    "pricing",
];

/// Rows per `INSERT … UNNEST` statement.
const BATCH: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportSummary {
    pub credentials: usize,
    pub models: usize,
    pub quota_rules: usize,
    pub requests: usize,
    pub pricing: usize,
}

impl std::fmt::Display for ImportSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "imported: {} credentials, {} models, {} quota rules, {} requests, {} pricing rows",
            self.credentials, self.models, self.quota_rules, self.requests, self.pricing
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(
        "the target database is not empty (table {0} has rows); import only into a fresh database"
    )]
    NotEmpty(String),
    #[error(
        "proxy.db has schema version {0}, expected {SQLITE_SCHEMA_VERSION}: upgrade it with the cli-router release first"
    )]
    WrongSchemaVersion(i32),
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("postgres: {0}")]
    Pg(#[from] sqlx::Error),
    #[error("config: {0}")]
    Config(#[from] ConfigError),
}

/// Copy `proxy_db` (and `pricing_db`, when given) into the empty database
/// behind `pool`. Credential secrets are encrypted with `secrets`.
pub async fn import_sqlite(
    pool: &PgPool,
    secrets: Arc<SecretBox>,
    proxy_db: &Path,
    pricing_db: Option<&Path>,
) -> Result<ImportSummary, ImportError> {
    let proxy = open_read_only(proxy_db)?;
    let version: i32 = proxy.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != SQLITE_SCHEMA_VERSION {
        return Err(ImportError::WrongSchemaVersion(version));
    }
    let config = read_config(&proxy)?;
    let requests = read_requests(&proxy)?;
    let pricing = match pricing_db {
        Some(path) => read_pricing(&open_read_only(path)?)?,
        None => Vec::new(),
    };

    let converted: Vec<String> = proxy
        .prepare(
            "SELECT name FROM credentials WHERE auth_type IN ('passthrough', 'codex_auto')
             ORDER BY position",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut tx = pool.begin().await?;
    for table in TARGET_TABLES {
        // `table` comes from the constant list above, never from input.
        let has_rows: bool = sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM {table})"))
            .fetch_one(&mut *tx)
            .await?;
        if has_rows {
            return Err(ImportError::NotEmpty(table.to_string()));
        }
    }

    PgConfigRepository::new(pool.clone(), secrets)
        .save_in(&mut tx, &config)
        .await?;
    for chunk in requests.chunks(BATCH) {
        insert_requests(&mut tx, chunk).await?;
    }
    for chunk in pricing.chunks(BATCH) {
        insert_pricing(&mut tx, chunk).await?;
    }
    tx.commit().await?;
    if !converted.is_empty() {
        tracing::warn!(
            credentials = ?converted,
            "passthrough and codex_auto credentials were imported as openai_oauth without \
             tokens; they need a new login or key before they can serve requests"
        );
    }

    Ok(ImportSummary {
        credentials: config.credentials.len(),
        models: config.models.len(),
        quota_rules: config.quota.len(),
        requests: requests.len(),
        pricing: pricing.len(),
    })
}

/// Opens an idle copy as immutable: SQLite then takes no locks and creates no
/// `-shm`/`-wal` files, so a WAL-mode `.backup` copy also opens in a directory
/// the hub's user cannot write (the VPS import mount).
fn open_read_only(path: &Path) -> Result<Connection, rusqlite::Error> {
    let escaped: String = path
        .to_string_lossy()
        .chars()
        .map(|c| match c {
            '%' => "%25".to_string(),
            '?' => "%3f".to_string(),
            '#' => "%23".to_string(),
            c => c.to_string(),
        })
        .collect();
    Connection::open_with_flags(
        format!("file:{escaped}?immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn setting(conn: &Connection, key: &str) -> Result<Option<String>, rusqlite::Error> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
}

fn read_config(conn: &Connection) -> Result<Config, ImportError> {
    let defaults = Config::default();
    let port = setting(conn, "port")?
        .and_then(|s| s.parse().ok())
        .unwrap_or(defaults.port);
    let affinity = AffinityConfig {
        enabled: setting(conn, "affinity_enabled")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(defaults.affinity.enabled),
        headers: setting(conn, "affinity_headers")?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(defaults.affinity.headers),
    };
    let router = RouterSettings {
        num_retries: setting(conn, "num_retries")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        request_timeout_secs: setting(conn, "request_timeout_secs")?.and_then(|s| s.parse().ok()),
    };
    Ok(Config {
        port,
        credentials: read_credentials(conn)?,
        models: read_models(conn)?,
        affinity,
        quota: read_quota(conn)?,
        router,
    })
}

fn read_credentials(conn: &Connection) -> Result<Vec<CredentialConfig>, ImportError> {
    let mut stmt = conn.prepare(
        "SELECT name, kind, mode, base_url, openai_base_url, format_mode, thinking_mode,
                max_concurrent, sanitize_empty_tools, auth_type, auth_api_key, auth_bearer,
                auth_access_token, auth_refresh_token, auth_expires_at_ms
         FROM credentials ORDER BY position",
    )?;
    let rows = stmt.query_map([], |row| {
        let name: String = row.get(0)?;
        let auth_type: String = row.get(9)?;
        let expires: Option<i64> = row.get(14)?;
        // The hub has neither the client's own auth headers (passthrough) nor
        // ~/.codex/auth.json (codex_auto): both become an OpenAI OAuth login
        // still to be done.
        let auth = if matches!(auth_type.as_str(), "passthrough" | "codex_auto") {
            Ok(AuthConfig::OpenAiOAuth {
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at_ms: 0,
            })
        } else {
            columns_to_auth(
                &name,
                &auth_type,
                row.get(10)?,
                row.get(11)?,
                row.get(12)?,
                row.get(13)?,
                expires.map(|v| v.max(0) as u64),
            )
        };
        let kind = parse_kind(&row.get::<_, String>(1)?);
        let mode = ProviderMode::parse(&row.get::<_, String>(2)?).unwrap_or_default();
        let anthropic_base_url = row.get::<_, Option<String>>(3)?.filter(|s| !s.is_empty());
        let openai_base_url = row.get::<_, Option<String>>(4)?.filter(|s| !s.is_empty());
        let format_mode = parse_format_mode(&row.get::<_, String>(5)?);
        let thinking_mode = parse_thinking_mode(&row.get::<_, String>(6)?);
        let max_concurrent = row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as usize);
        let sanitize_empty_tools = row.get::<_, i64>(8)? != 0;
        Ok(auth.map(|auth| CredentialConfig {
            name,
            kind,
            mode,
            anthropic_base_url,
            openai_base_url,
            format_mode,
            thinking_mode,
            max_concurrent,
            sanitize_empty_tools,
            auth,
        }))
    })?;
    let mut credentials = Vec::new();
    for row in rows {
        credentials.push(row??);
    }
    Ok(credentials)
}

fn read_models(conn: &Connection) -> Result<Vec<ModelEntry>, ImportError> {
    let mut stmt = conn.prepare("SELECT name, strategy, targets FROM models ORDER BY position")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(name, strategy, targets)| {
            let targets: Vec<ModelTarget> = serde_json::from_str(&targets).map_err(|e| {
                ConfigError::Validation(format!("model '{name}': invalid stored targets: {e}"))
            })?;
            Ok(ModelEntry {
                name,
                strategy: parse_strategy(&strategy),
                targets,
            })
        })
        .collect()
}

fn read_quota(conn: &Connection) -> Result<Vec<QuotaRule>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT provider, window, max_requests, max_input_tokens, max_output_tokens, warn_pct
         FROM quota_rules ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(QuotaRule {
            provider: row.get(0)?,
            window: row.get(1)?,
            max_requests: row.get(2)?,
            max_input_tokens: row.get(3)?,
            max_output_tokens: row.get(4)?,
            warn_pct: row.get(5)?,
        })
    })?;
    rows.collect()
}

struct RequestRow {
    id: String,
    provider: String,
    model: String,
    upstream_model: Option<String>,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    error_message: Option<String>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    cost_usd: Option<f64>,
    translation_direction: Option<String>,
}

/// Epoch ms → `timestamptz`, clamped to the years Postgres stores (1..9999).
fn ms_to_ts(ms: i64) -> DateTime<Utc> {
    let ms = ms.clamp(-62_135_596_800_000, 253_402_300_799_999);
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

fn read_requests(conn: &Connection) -> Result<Vec<RequestRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, provider, model, upstream_model, status, started_at, finished_at,
                error_message, input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, cost_usd, translation_direction
         FROM requests ORDER BY started_at",
    )?;
    let rows = stmt.query_map([], |row| {
        let text = |i: usize| -> rusqlite::Result<String> {
            Ok(pg_text(&row.get::<_, String>(i)?).into_owned())
        };
        let opt_text = |i: usize| -> rusqlite::Result<Option<String>> {
            Ok(row
                .get::<_, Option<String>>(i)?
                .map(|s| pg_text(&s).into_owned()))
        };
        Ok(RequestRow {
            id: text(0)?,
            provider: text(1)?,
            model: text(2)?,
            upstream_model: opt_text(3)?,
            status: text(4)?,
            started_at: ms_to_ts(row.get(5)?),
            finished_at: row.get::<_, Option<i64>>(6)?.map(ms_to_ts),
            error_message: opt_text(7)?,
            input_tokens: row.get(8)?,
            output_tokens: row.get(9)?,
            cache_read_tokens: row.get(10)?,
            cache_creation_tokens: row.get(11)?,
            cost_usd: row.get(12)?,
            translation_direction: opt_text(13)?,
        })
    })?;
    rows.collect()
}

async fn insert_requests(
    conn: &mut sqlx::PgConnection,
    rows: &[RequestRow],
) -> Result<(), sqlx::Error> {
    macro_rules! col {
        ($f:ident) => {
            rows.iter().map(|r| r.$f.clone()).collect::<Vec<_>>()
        };
    }
    sqlx::query!(
        r#"INSERT INTO requests (id, provider, model, upstream_model, status, started_at,
               finished_at, error_message, input_tokens, output_tokens, cache_read_tokens,
               cache_creation_tokens, cost_usd, translation_direction)
           SELECT id, provider, model, upstream_model, status, started_at, finished_at,
                  error_message, input_tokens, output_tokens, cache_read_tokens,
                  cache_creation_tokens, cost_usd::numeric, translation_direction
           FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::text[],
                       $6::timestamptz[], $7::timestamptz[], $8::text[], $9::int8[],
                       $10::int8[], $11::int8[], $12::int8[], $13::float8[], $14::text[])
             AS t(id, provider, model, upstream_model, status, started_at, finished_at,
                  error_message, input_tokens, output_tokens, cache_read_tokens,
                  cache_creation_tokens, cost_usd, translation_direction)"#,
        &col!(id),
        &col!(provider),
        &col!(model),
        &col!(upstream_model) as &[Option<String>],
        &col!(status),
        &col!(started_at),
        &col!(finished_at) as &[Option<DateTime<Utc>>],
        &col!(error_message) as &[Option<String>],
        &col!(input_tokens) as &[Option<i64>],
        &col!(output_tokens) as &[Option<i64>],
        &col!(cache_read_tokens) as &[Option<i64>],
        &col!(cache_creation_tokens) as &[Option<i64>],
        &col!(cost_usd) as &[Option<f64>],
        &col!(translation_direction) as &[Option<String>],
    )
    .execute(conn)
    .await?;
    Ok(())
}

struct PricingRow {
    lookup_key: String,
    model_id: String,
    provider_id: String,
    input_per_token: f64,
    output_per_token: f64,
    cache_read_per_token: Option<f64>,
    cache_write_per_token: Option<f64>,
    last_synced_at: NaiveDate,
}

/// `pricing.db` stores the sync day as days since 1970-01-01.
fn days_to_date(days: i64) -> NaiveDate {
    NaiveDate::default()
        .checked_add_signed(chrono::Duration::days(days))
        .unwrap_or_default()
}

fn read_pricing(conn: &Connection) -> Result<Vec<PricingRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT lookup_key, model_id, provider_id, input_per_token, output_per_token,
                cache_read_per_token, cache_write_per_token, last_synced_at
         FROM pricing ORDER BY lookup_key",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(PricingRow {
            lookup_key: row.get(0)?,
            model_id: row.get(1)?,
            provider_id: row.get(2)?,
            input_per_token: row.get(3)?,
            output_per_token: row.get(4)?,
            cache_read_per_token: row.get(5)?,
            cache_write_per_token: row.get(6)?,
            last_synced_at: days_to_date(row.get(7)?),
        })
    })?;
    rows.collect()
}

async fn insert_pricing(
    conn: &mut sqlx::PgConnection,
    rows: &[PricingRow],
) -> Result<(), sqlx::Error> {
    macro_rules! col {
        ($f:ident) => {
            rows.iter().map(|r| r.$f.clone()).collect::<Vec<_>>()
        };
    }
    sqlx::query!(
        r#"INSERT INTO pricing (lookup_key, model_id, provider_id, input_per_token,
               output_per_token, cache_read_per_token, cache_write_per_token, last_synced_at)
           SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::float8[],
                                $5::float8[], $6::float8[], $7::float8[], $8::date[])"#,
        &col!(lookup_key),
        &col!(model_id),
        &col!(provider_id),
        &col!(input_per_token),
        &col!(output_per_token),
        &col!(cache_read_per_token) as &[Option<f64>],
        &col!(cache_write_per_token) as &[Option<f64>],
        &col!(last_synced_at),
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `.backup` copy of the live proxy.db is in WAL mode; on the VPS it sits
    /// in a directory the hub's user cannot write, so SQLite cannot create the
    /// `-shm` file a normal read-only open of a WAL database needs.
    #[cfg(unix)]
    #[test]
    fn opens_a_wal_database_in_a_read_only_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "llm-hub-import-wal-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("proxy.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (7);")
                .unwrap();
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let got = open_read_only(&db)
            .and_then(|c| c.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0)));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got.unwrap(), 7);
    }

    #[test]
    fn days_since_epoch_become_dates() {
        assert_eq!(
            days_to_date(0),
            NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()
        );
        assert_eq!(
            days_to_date(20_440),
            NaiveDate::from_ymd_opt(2025, 12, 18).unwrap()
        );
    }

    #[test]
    fn out_of_range_ms_are_clamped() {
        assert_eq!(ms_to_ts(i64::MAX).format("%Y").to_string(), "9999");
        assert_eq!(ms_to_ts(i64::MIN).format("%Y").to_string(), "0001");
        assert_eq!(
            ms_to_ts(1_766_000_000_123).timestamp_millis(),
            1_766_000_000_123
        );
    }

    #[test]
    fn summary_line_matches_the_cli_contract() {
        let s = ImportSummary {
            credentials: 3,
            models: 2,
            quota_rules: 1,
            requests: 3,
            pricing: 2,
        };
        assert_eq!(
            s.to_string(),
            "imported: 3 credentials, 2 models, 1 quota rules, 3 requests, 2 pricing rows"
        );
    }
}
