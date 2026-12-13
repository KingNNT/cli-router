//! Shared harness: a full proxy (data plane + admin) built from a real
//! `Config`, with an in-memory request log, served on an ephemeral port.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use proxy::adapters::oauth::OAuthSessionStore;
use proxy::adapters::providers::{LiveProvider, build_from_config};
use proxy::adapters::quota::InMemoryQuota;
use proxy::adapters::storage::db_config::DbConfigRepository;
use proxy::adapters::storage::{SqliteRequestLogRepository, ensure_current};
use proxy::application::ports::{ConfigRepository, QuotaPort, RequestLogPort, RequestLogReadPort};
use proxy::application::use_cases::*;
use proxy::config::{
    AuthConfig, Config, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, RoutingStrategy, ThinkingLevel, ThinkingMode,
};
use proxy::frameworks::{AdminState, build_router};
use shared::adapters::clock::SystemClock;
use shared::application::ports::{Clock, PricingRepository};

pub struct NullPricing;
impl PricingRepository for NullPricing {
    fn upsert_many(
        &self,
        _: &[shared::domain::entities::ModelPricing],
    ) -> Result<usize, shared::application::errors::ApplicationError> {
        Ok(0)
    }
    fn find_many(
        &self,
        _: &[String],
    ) -> Result<
        std::collections::HashMap<String, shared::domain::entities::ModelPricing>,
        shared::application::errors::ApplicationError,
    > {
        Ok(Default::default())
    }
    fn list(
        &self,
    ) -> Result<
        Vec<shared::domain::entities::ModelPricing>,
        shared::application::errors::ApplicationError,
    > {
        Ok(Vec::new())
    }
    fn last_sync(
        &self,
    ) -> Result<Option<chrono::NaiveDate>, shared::application::errors::ApplicationError> {
        Ok(None)
    }
}

/// A credential serving both wire formats from `base_url` (OpenAI under `/v1`).
pub fn credential(name: &str, base_url: &str) -> CredentialConfig {
    CredentialConfig {
        name: name.into(),
        mode: ProviderMode::Enabled,
        kind: ProviderKind::Anthropic,
        auth: AuthConfig::Passthrough,
        anthropic_base_url: Some(base_url.into()),
        openai_base_url: Some(format!("{base_url}/v1")),
        format_mode: FormatMode::Both,
        thinking_mode: ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    }
}

/// A target sending `model` (`*` = the client's name) to `credential`.
pub fn target(credential: &str, model: &str) -> ModelTarget {
    ModelTarget {
        credential: credential.into(),
        model: model.into(),
        thinking_level: ThinkingLevel::Unset,
        thinking_force: false,
        format: None,
    }
}

/// Model entry `name` served by one target.
pub fn model(name: &str, credential: &str, upstream_model: &str) -> ModelEntry {
    ModelEntry {
        name: name.into(),
        strategy: RoutingStrategy::Failover,
        targets: vec![target(credential, upstream_model)],
    }
}

/// Model entry `pattern` passing the requested name through to `credential`.
pub fn passthrough(pattern: &str, credential: &str) -> ModelEntry {
    model(pattern, credential, "*")
}

pub fn config(credentials: Vec<CredentialConfig>, models: Vec<ModelEntry>) -> Config {
    Config {
        port: 0,
        proxy_db: PathBuf::new(),
        pricing_db: PathBuf::new(),
        credentials,
        models,
        affinity: proxy::config::AffinityConfig {
            enabled: false,
            headers: vec![],
        },
        quota: vec![],
        router: Default::default(),
    }
}

/// Credential `base` (unreachable); models `smart` (→ claude-sonnet-4),
/// exact `glm-5`, and the catch-all `*`.
pub fn config_with_models() -> Config {
    config(
        vec![credential("base", "http://127.0.0.1:1")],
        vec![
            model("smart", "base", "claude-sonnet-4"),
            passthrough("glm-5", "base"),
            passthrough("*", "base"),
        ],
    )
}

pub struct Proxy {
    pub base: String,
    pub read: Arc<dyn RequestLogReadPort>,
}

impl std::fmt::Display for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.base)
    }
}

pub async fn start_with_config(cfg: Config) -> Proxy {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let repo = Arc::new(SqliteRequestLogRepository::new(Arc::new(Mutex::new(conn))));
    let read: Arc<dyn RequestLogReadPort> = repo.clone();
    let metrics = Arc::new(proxy::adapters::metrics::Metrics::new());
    let request_log: Arc<dyn RequestLogPort> = Arc::new(
        proxy::adapters::metrics::MetricsRequestLog::new(repo, metrics.clone()),
    );

    let http = reqwest::Client::new();
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let initial = build_from_config(&cfg, http.clone(), quota.clone()).unwrap();
    let live = Arc::new(LiveProvider::new(initial, quota.clone()));

    let config_conn = rusqlite::Connection::open_in_memory().unwrap();
    ensure_current(&config_conn).unwrap();
    let repo_cfg: Arc<dyn ConfigRepository> =
        Arc::new(DbConfigRepository::new(config_conn, ":memory:".to_string()));
    let cfg = Arc::new(RwLock::new(cfg));
    let oauth = Arc::new(OAuthSessionStore::new());
    let openai = || Arc::new(proxy::adapters::oauth::openai::OAuthSessionStore::new());
    let muse = || Arc::new(proxy::adapters::oauth::muse::MuseSessionStore::new());
    let admin = AdminState {
        get_status: Arc::new(GetStatus::new(read.clone(), 0, cfg.clone(), false)),
        get_config: Arc::new(GetConfig::new(cfg.clone())),
        get_recent: Arc::new(GetRecentRequests::new(read.clone())),
        update_config: Arc::new(UpdateConfig::new(
            cfg.clone(),
            repo_cfg.clone(),
            live.clone(),
            http.clone(),
        )),
        get_credential_kinds: Arc::new(GetCredentialKinds::new()),
        patch_config: Arc::new(PatchConfig::new(
            cfg.clone(),
            repo_cfg.clone(),
            live.clone(),
            http.clone(),
        )),
        test_credential: Arc::new(TestCredential::new(cfg.clone(), http.clone())),
        start_oauth: Arc::new(StartAnthropicOAuth::new(oauth.clone())),
        complete_oauth: Arc::new(CompleteAnthropicOAuth::new(
            oauth,
            http.clone(),
            cfg.clone(),
            repo_cfg.clone(),
            live.clone(),
        )),
        start_openai_oauth: Arc::new(StartOpenAiOAuth::new(openai())),
        complete_openai_oauth: Arc::new(CompleteOpenAiOAuth::new(
            openai(),
            http.clone(),
            cfg.clone(),
            repo_cfg.clone(),
            live.clone(),
        )),
        start_muse_login: Arc::new(StartMuseLogin::new(
            muse(),
            Default::default(),
            http.clone(),
        )),
        complete_muse_login: Arc::new(CompleteMuseLogin::new(
            muse(),
            Default::default(),
            http,
            cfg.clone(),
            repo_cfg,
            live.clone(),
        )),
        usage_summary: Arc::new(GetUsageSummary::new(read.clone())),
        quota_status: Arc::new(GetQuotaStatus::new(quota.clone())),
        account_usage: Arc::new(GetAccountUsage::new(
            Arc::new(std::collections::HashMap::new()),
            read.clone(),
        )),
        metrics,
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let use_case = Arc::new(HandleMessages::new(
        live,
        request_log,
        Arc::new(NullPricing),
        clock,
        user_id,
        quota,
    ));
    let app = build_router(use_case, admin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Proxy {
        base: format!("http://{addr}"),
        read,
    }
}
