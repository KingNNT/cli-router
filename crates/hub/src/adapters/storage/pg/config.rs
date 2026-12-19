//! `PgConfigRepository` — config in Postgres, credential secrets encrypted.
//!
//! Same tables and semantics as the SQLite repository it replaces: settings
//! are key/value rows, credentials and models keep list order in `position`,
//! and `save` replaces everything in one transaction. Secret columns hold
//! [`SecretBox`] ciphertext; this is the only place that decrypts them.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

use crate::adapters::storage::config_columns::{
    auth_to_columns, columns_to_auth, format_mode_to_str, kind_to_str, parse_format_mode,
    parse_kind, parse_strategy, parse_thinking_mode, strategy_to_str, thinking_mode_to_str,
};
use crate::adapters::storage::secrets::SecretBox;
use crate::application::ports::ConfigRepository;
use crate::config::{
    AffinityConfig, Config, ConfigError, CredentialConfig, ModelEntry, ModelTarget, ProviderMode,
    QuotaRule, RouterSettings,
};

fn db_err(e: sqlx::Error) -> ConfigError {
    ConfigError::Validation(format!("database: {e}"))
}

pub struct PgConfigRepository {
    pool: PgPool,
    secrets: Arc<SecretBox>,
}

impl PgConfigRepository {
    pub fn new(pool: PgPool, secrets: Arc<SecretBox>) -> Self {
        Self { pool, secrets }
    }

    /// Replace the stored config with `config` on `conn`; the caller owns the
    /// transaction (`save` and the SQLite importer).
    pub async fn save_in(
        &self,
        conn: &mut PgConnection,
        config: &Config,
    ) -> Result<(), ConfigError> {
        sqlx::query!("DELETE FROM settings")
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        let headers = serde_json::to_string(&config.affinity.headers)
            .map_err(|e| ConfigError::Validation(e.to_string()))?;
        let mut settings = vec![
            ("port", config.port.to_string()),
            ("affinity_enabled", config.affinity.enabled.to_string()),
            ("affinity_headers", headers),
            ("num_retries", config.router.num_retries.to_string()),
        ];
        if let Some(t) = config.router.request_timeout_secs {
            settings.push(("request_timeout_secs", t.to_string()));
        }
        for (k, v) in settings {
            sqlx::query!("INSERT INTO settings (key, value) VALUES ($1, $2)", k, v)
                .execute(&mut *conn)
                .await
                .map_err(db_err)?;
        }

        sqlx::query!("DELETE FROM credentials")
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        for (i, c) in config.credentials.iter().enumerate() {
            let (auth_type, api_key, bearer, access_token, refresh_token, expires_at_ms) =
                auth_to_columns(&c.auth);
            sqlx::query!(
                r#"INSERT INTO credentials (position, name, kind, mode, base_url, openai_base_url,
                       format_mode, thinking_mode, max_concurrent, sanitize_empty_tools, auth_type,
                       auth_api_key, auth_bearer, auth_access_token, auth_refresh_token,
                       auth_expires_at)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)"#,
                i as i32,
                c.name,
                kind_to_str(c.kind),
                c.mode.as_str(),
                c.anthropic_base_url,
                c.openai_base_url,
                format_mode_to_str(c.format_mode),
                thinking_mode_to_str(c.thinking_mode),
                c.max_concurrent.map(|v| v as i32),
                c.sanitize_empty_tools,
                auth_type,
                self.seal(api_key),
                self.seal(bearer),
                self.seal(access_token),
                self.seal(refresh_token),
                expires_at_ms.and_then(ms_to_ts),
            )
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        }

        sqlx::query!("DELETE FROM models")
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        for (i, m) in config.models.iter().enumerate() {
            let targets = serde_json::to_value(&m.targets)
                .map_err(|e| ConfigError::Validation(e.to_string()))?;
            sqlx::query!(
                "INSERT INTO models (position, name, strategy, targets) VALUES ($1, $2, $3, $4)",
                i as i32,
                m.name,
                strategy_to_str(m.strategy),
                targets
            )
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        }

        sqlx::query!("DELETE FROM quota_rules")
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        for q in &config.quota {
            sqlx::query!(
                r#"INSERT INTO quota_rules
                       (provider, "window", max_requests, max_input_tokens, max_output_tokens, warn_pct)
                   VALUES ($1, $2, $3, $4, $5, $6)"#,
                q.provider,
                q.window,
                q.max_requests.map(|v| v as i64),
                q.max_input_tokens.map(|v| v as i64),
                q.max_output_tokens.map(|v| v as i64),
                i32::from(q.warn_pct),
            )
            .execute(&mut *conn)
            .await
            .map_err(db_err)?;
        }

        Ok(())
    }

    fn seal(&self, v: Option<String>) -> Option<Vec<u8>> {
        v.map(|s| self.secrets.seal(&s))
    }

    fn open(&self, credential: &str, v: Option<Vec<u8>>) -> Result<Option<String>, ConfigError> {
        v.map(|bytes| {
            self.secrets.open(&bytes).map_err(|_| {
                ConfigError::Validation(format!(
                    "cannot decrypt credential '{credential}': wrong LLM_HUB_MASTER_KEY?"
                ))
            })
        })
        .transpose()
    }
}

fn ms_to_ts(ms: u64) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp_millis(i64::try_from(ms).ok()?)
}

fn ts_to_ms(ts: DateTime<Utc>) -> u64 {
    ts.timestamp_millis().max(0) as u64
}

#[async_trait]
impl ConfigRepository for PgConfigRepository {
    async fn load(&self) -> Result<Config, ConfigError> {
        let settings: std::collections::HashMap<String, String> =
            sqlx::query!("SELECT key, value FROM settings")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(|r| (r.key, r.value))
                .collect();
        let setting = |k: &str| settings.get(k).cloned();
        let defaults = Config::default();

        let credential_rows = sqlx::query!(
            r#"SELECT name, kind, mode, base_url, openai_base_url, format_mode, thinking_mode,
                      max_concurrent, sanitize_empty_tools, auth_type, auth_api_key, auth_bearer,
                      auth_access_token, auth_refresh_token, auth_expires_at
               FROM credentials ORDER BY position"#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let mut credentials = Vec::with_capacity(credential_rows.len());
        for r in credential_rows {
            let auth = columns_to_auth(
                &r.name,
                &r.auth_type,
                self.open(&r.name, r.auth_api_key)?,
                self.open(&r.name, r.auth_bearer)?,
                self.open(&r.name, r.auth_access_token)?,
                self.open(&r.name, r.auth_refresh_token)?,
                r.auth_expires_at.map(ts_to_ms),
            )?;
            credentials.push(CredentialConfig {
                kind: parse_kind(&r.kind),
                mode: ProviderMode::parse(&r.mode).unwrap_or_default(),
                anthropic_base_url: r.base_url.filter(|s| !s.is_empty()),
                openai_base_url: r.openai_base_url.filter(|s| !s.is_empty()),
                format_mode: parse_format_mode(&r.format_mode),
                thinking_mode: parse_thinking_mode(&r.thinking_mode),
                max_concurrent: r.max_concurrent.map(|v| v.max(0) as usize),
                sanitize_empty_tools: r.sanitize_empty_tools,
                auth,
                name: r.name,
            });
        }

        let models = sqlx::query!("SELECT name, strategy, targets FROM models ORDER BY position")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| {
                let targets: Vec<ModelTarget> = serde_json::from_value(r.targets).map_err(|e| {
                    ConfigError::Validation(format!(
                        "model '{}': invalid stored targets: {e}",
                        r.name
                    ))
                })?;
                Ok(ModelEntry {
                    name: r.name,
                    strategy: parse_strategy(&r.strategy),
                    targets,
                })
            })
            .collect::<Result<Vec<_>, ConfigError>>()?;

        let quota = sqlx::query!(
            r#"SELECT provider, "window", max_requests, max_input_tokens, max_output_tokens, warn_pct
               FROM quota_rules ORDER BY id"#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|r| QuotaRule {
            provider: r.provider,
            window: r.window,
            max_requests: r.max_requests.map(|v| v.max(0) as u64),
            max_input_tokens: r.max_input_tokens.map(|v| v.max(0) as u64),
            max_output_tokens: r.max_output_tokens.map(|v| v.max(0) as u64),
            warn_pct: r.warn_pct.clamp(0, 100) as u8,
        })
        .collect();

        Ok(Config {
            port: setting("port")
                .and_then(|s| s.parse().ok())
                .unwrap_or(defaults.port),
            affinity: AffinityConfig {
                enabled: setting("affinity_enabled")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(defaults.affinity.enabled),
                headers: setting("affinity_headers")
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(defaults.affinity.headers),
            },
            router: RouterSettings {
                num_retries: setting("num_retries")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                request_timeout_secs: setting("request_timeout_secs").and_then(|s| s.parse().ok()),
            },
            credentials,
            models,
            quota,
        })
    }

    async fn save(&self, config: &Config) -> Result<(), ConfigError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        self.save_in(&mut tx, config).await?;
        tx.commit().await.map_err(db_err)
    }
}
