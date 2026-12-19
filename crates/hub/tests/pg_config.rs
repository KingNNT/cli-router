#![cfg(feature = "pg-tests")]
//! `PgConfigRepository` against a real Postgres (`mise run test:pg`).

use std::sync::Arc;

use base64::Engine;
use hub::adapters::storage::pg::config::PgConfigRepository;
use hub::adapters::storage::secrets::SecretBox;
use hub::application::ports::ConfigRepository;
use hub::config::{
    AuthConfig, Config, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, QuotaRule, RouterSettings, RoutingStrategy, ThinkingLevel, ThinkingMode,
    WireFormat,
};
use sqlx::PgPool;

/// The four encrypted auth columns of one credential row.
type SecretColumns = (
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

fn secrets(byte: u8) -> Arc<SecretBox> {
    let key = base64::engine::general_purpose::STANDARD.encode([byte; 32]);
    Arc::new(SecretBox::from_base64(&key).unwrap())
}

fn credential(name: &str, kind: ProviderKind, auth: AuthConfig) -> CredentialConfig {
    CredentialConfig {
        name: name.into(),
        mode: ProviderMode::Enabled,
        kind,
        auth,
        anthropic_base_url: None,
        openai_base_url: None,
        format_mode: FormatMode::Both,
        thinking_mode: ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    }
}

fn full_config() -> Config {
    let mut zai = credential(
        "zai",
        ProviderKind::Zai,
        AuthConfig::Bearer {
            value: "bearer-secret".into(),
        },
    );
    zai.anthropic_base_url = Some("https://example.com".into());
    zai.openai_base_url = Some("https://example.com/v1".into());
    zai.format_mode = FormatMode::OpenAi;
    zai.thinking_mode = ThinkingMode::StripAll;
    zai.max_concurrent = Some(4);
    zai.sanitize_empty_tools = true;
    zai.mode = ProviderMode::Monitor;

    let mut target = ModelTarget {
        credential: "zai".into(),
        model: "glm-5".into(),
        thinking_level: ThinkingLevel::High,
        thinking_force: true,
        format: Some(WireFormat::OpenAi),
    };
    target.thinking_level = ThinkingLevel::High;

    Config {
        port: 9999,
        credentials: vec![
            credential(
                "claude",
                ProviderKind::Anthropic,
                AuthConfig::AnthropicOAuth {
                    access_token: "at-secret".into(),
                    refresh_token: "rt-secret".into(),
                    expires_at_ms: 1_767_000_000_123,
                },
            ),
            credential(
                "openai",
                ProviderKind::OpenAi,
                AuthConfig::OpenAiOAuth {
                    access_token: "oat".into(),
                    refresh_token: "ort".into(),
                    expires_at_ms: 42,
                },
            ),
            credential(
                "ds",
                ProviderKind::DeepSeek,
                AuthConfig::ApiKey {
                    value: "sk-secret".into(),
                },
            ),
            zai,
        ],
        models: vec![ModelEntry {
            name: "glm-*".into(),
            strategy: RoutingStrategy::RoundRobin,
            targets: vec![target],
        }],
        quota: vec![QuotaRule {
            provider: "zai".into(),
            window: "rolling:1h".into(),
            max_requests: Some(100),
            max_input_tokens: None,
            max_output_tokens: Some(7),
            warn_pct: 70,
        }],
        router: RouterSettings {
            num_retries: 2,
            request_timeout_secs: Some(600),
        },
        ..Config::default()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn save_then_load_round_trips(pool: PgPool) {
    let repo = PgConfigRepository::new(pool, secrets(1));
    let mut cfg = full_config();
    cfg.affinity.enabled = false;
    cfg.affinity.headers = vec!["x-session".into()];

    repo.save(&cfg).await.unwrap();
    let loaded = repo.load().await.unwrap();

    assert_eq!(loaded.port, 9999);
    assert_eq!(
        format!("{:?}", loaded.credentials),
        format!("{:?}", cfg.credentials)
    );
    assert_eq!(loaded.models, cfg.models);
    assert_eq!(format!("{:?}", loaded.quota), format!("{:?}", cfg.quota));
    assert_eq!(loaded.router, cfg.router);
    assert!(!loaded.affinity.enabled);
    assert_eq!(loaded.affinity.headers, vec!["x-session".to_string()]);
}

#[sqlx::test(migrations = "./migrations")]
async fn save_replaces_previous_lists(pool: PgPool) {
    let repo = PgConfigRepository::new(pool, secrets(1));
    repo.save(&full_config()).await.unwrap();
    let mut smaller = full_config();
    smaller.credentials.truncate(1);
    smaller.models.clear();
    smaller.quota.clear();
    smaller.router.request_timeout_secs = None;
    repo.save(&smaller).await.unwrap();

    let loaded = repo.load().await.unwrap();
    assert_eq!(loaded.credentials.len(), 1);
    assert!(loaded.models.is_empty());
    assert!(loaded.quota.is_empty());
    assert_eq!(loaded.router.request_timeout_secs, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn secrets_are_not_stored_in_plaintext(pool: PgPool) {
    let repo = PgConfigRepository::new(pool.clone(), secrets(1));
    repo.save(&full_config()).await.unwrap();

    let rows: Vec<SecretColumns> = sqlx::query_as(
        "select auth_api_key, auth_bearer, auth_access_token, auth_refresh_token \
             from credentials",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let all: Vec<u8> = rows
        .into_iter()
        .flat_map(|(a, b, c, d)| [a, b, c, d])
        .flatten()
        .flatten()
        .collect();
    assert!(!all.is_empty(), "secret columns should hold ciphertext");
    for plain in ["sk-secret", "bearer-secret", "at-secret", "rt-secret"] {
        assert!(
            !all.windows(plain.len()).any(|w| w == plain.as_bytes()),
            "{plain} stored in plaintext"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn load_with_wrong_key_names_the_credential(pool: PgPool) {
    PgConfigRepository::new(pool.clone(), secrets(1))
        .save(&full_config())
        .await
        .unwrap();
    let before: Vec<Option<Vec<u8>>> =
        sqlx::query_scalar("select auth_access_token from credentials order by position")
            .fetch_all(&pool)
            .await
            .unwrap();

    let err = PgConfigRepository::new(pool.clone(), secrets(2))
        .load()
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("'claude'"),
        "error should name the credential: {err}"
    );
    assert!(err.contains("LLM_HUB_MASTER_KEY"), "{err}");

    let after: Vec<Option<Vec<u8>>> =
        sqlx::query_scalar("select auth_access_token from credentials order by position")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        before, after,
        "a failed load must not touch stored ciphertext"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn load_returns_defaults_when_empty(pool: PgPool) {
    let loaded = PgConfigRepository::new(pool, secrets(1))
        .load()
        .await
        .unwrap();
    let defaults = Config::default();
    assert_eq!(loaded.port, defaults.port);
    assert!(loaded.credentials.is_empty());
    assert!(loaded.models.is_empty());
    assert_eq!(loaded.router, defaults.router);
    assert_eq!(loaded.affinity.enabled, defaults.affinity.enabled);
}
