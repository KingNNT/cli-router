//! End-to-end proxy integration test against a wiremock upstream.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use proxy::adapters::providers::AuthHeader;
use proxy::adapters::providers::upstream::{Quirks, UpstreamProvider};
use proxy::adapters::storage::{SqliteRequestLogRepository, ensure_current};
use proxy::application::ports::{Provider, RequestLogPort};
use proxy::application::use_cases::HandleMessages;
use rusqlite::Connection;
use shared::adapters::clock::SystemClock;
use shared::application::ports::{Clock, PricingRepository};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

struct NullPricing;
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
        Ok(std::collections::HashMap::new())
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
    ) -> Result<Option<NaiveDate>, shared::application::errors::ApplicationError> {
        Ok(None)
    }
}

async fn start_proxy(upstream_url: String) -> (SocketAddr, Arc<Mutex<Connection>>) {
    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let local_user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let conn = Arc::new(Mutex::new(conn));

    let http = reqwest::Client::new();
    let provider: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
        "anthropic".to_string(),
        Some(upstream_url),
        None,
        AuthHeader::Passthrough,
        Quirks::none(),
        http,
    ));
    let repo = Arc::new(SqliteRequestLogRepository::new(conn.clone()));
    let request_log: Arc<dyn RequestLogPort> = repo.clone();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pricing: Arc<dyn PricingRepository> = Arc::new(NullPricing);

    let use_case = Arc::new(HandleMessages::new(
        provider,
        request_log,
        pricing,
        clock,
        local_user_id,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = proxy::frameworks::build_router(use_case, dummy_admin_state(repo));
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, conn)
}

fn dummy_admin_state(repo: Arc<SqliteRequestLogRepository>) -> proxy::frameworks::AdminState {
    use proxy::adapters::oauth::OAuthSessionStore;
    use proxy::adapters::providers::LiveProvider;
    use proxy::adapters::providers::upstream::{Quirks, UpstreamProvider};
    use proxy::adapters::storage::db_config::DbConfigRepository;
    use proxy::application::ports::{ConfigRepository, Provider, RequestLogReadPort};
    use proxy::application::use_cases::{
        CompleteAnthropicOAuth, CompleteOpenAiOAuth, GetConfig, GetQuotaStatus, GetRecentRequests,
        GetStatus, GetUsageSummary, StartAnthropicOAuth, StartOpenAiOAuth, TestCredential,
        UpdateConfig,
    };
    use proxy::config::Config;
    use std::path::PathBuf;
    use std::sync::RwLock;

    let read: Arc<dyn RequestLogReadPort> = repo;
    let cfg = Arc::new(RwLock::new(Config {
        port: 0,
        proxy_db: PathBuf::new(),
        pricing_db: PathBuf::new(),
        credentials: vec![],
        affinity: Default::default(),
        quota: Vec::new(),
        models: vec![],
        router: Default::default(),
    }));
    let oauth_sessions = Arc::new(OAuthSessionStore::new());
    let http = reqwest::Client::new();
    let stub_provider: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
        "anthropic".to_string(),
        Some("https://api.anthropic.com".to_string()),
        None,
        AuthHeader::Passthrough,
        Quirks::none(),
        http.clone(),
    ));
    let live = Arc::new(LiveProvider::new(
        stub_provider,
        Arc::new(proxy::adapters::quota::NoopQuota),
    ));

    // In-memory DB for config storage in tests
    let config_conn = rusqlite::Connection::open_in_memory().unwrap();
    proxy::adapters::storage::ensure_current(&config_conn).unwrap();
    let config_repo: Arc<dyn ConfigRepository> =
        Arc::new(DbConfigRepository::new(config_conn, ":memory:".to_string()));

    proxy::frameworks::AdminState {
        get_status: Arc::new(GetStatus::new(read.clone(), 0, cfg.clone(), false)),
        get_config: Arc::new(GetConfig::new(cfg.clone())),
        get_recent: Arc::new(GetRecentRequests::new(read.clone())),
        update_config: Arc::new(UpdateConfig::new(
            cfg.clone(),
            config_repo.clone(),
            live.clone(),
            http.clone(),
        )),
        get_credential_kinds: Arc::new(proxy::application::use_cases::GetCredentialKinds::new()),
        patch_config: Arc::new(proxy::application::use_cases::PatchConfig::new(
            cfg.clone(),
            config_repo.clone(),
            live.clone(),
            http.clone(),
        )),
        test_credential: Arc::new(TestCredential::new(cfg.clone(), http.clone())),
        start_oauth: Arc::new(StartAnthropicOAuth::new(oauth_sessions.clone())),
        complete_oauth: Arc::new(CompleteAnthropicOAuth::new(
            oauth_sessions,
            http.clone(),
            cfg.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        start_openai_oauth: {
            use proxy::adapters::oauth::openai::OAuthSessionStore as OpenAiSessionStore;
            Arc::new(StartOpenAiOAuth::new(Arc::new(OpenAiSessionStore::new())))
        },
        start_muse_login: Arc::new(proxy::application::use_cases::StartMuseLogin::new(
            Arc::new(proxy::adapters::oauth::muse::MuseSessionStore::new()),
            Default::default(),
            http.clone(),
        )),
        complete_muse_login: Arc::new(proxy::application::use_cases::CompleteMuseLogin::new(
            Arc::new(proxy::adapters::oauth::muse::MuseSessionStore::new()),
            Default::default(),
            http.clone(),
            cfg.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        complete_openai_oauth: {
            use proxy::adapters::oauth::openai::OAuthSessionStore as OpenAiSessionStore;
            Arc::new(CompleteOpenAiOAuth::new(
                Arc::new(OpenAiSessionStore::new()),
                http,
                cfg,
                config_repo,
                live,
            ))
        },
        usage_summary: Arc::new(GetUsageSummary::new(read.clone())),
        quota_status: Arc::new(GetQuotaStatus::new(Arc::new(
            proxy::adapters::quota::InMemoryQuota::new(vec![]),
        ))),
        account_usage: Arc::new(proxy::application::use_cases::admin::GetAccountUsage::new(
            Arc::new(std::collections::HashMap::new()),
            read.clone(),
        )),
        metrics: Arc::new(proxy::adapters::metrics::Metrics::new()),
    }
}

#[tokio::test]
async fn admin_status_returns_zero_counts_on_fresh_db() {
    let upstream = MockServer::start().await;
    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .get(format!("http://{proxy_addr}/admin/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["total_requests"], 0);
    assert!(body["uptime_seconds"].is_number());
    assert!(body["requests_by_provider"].is_object());
    assert!(body["requests_by_status"].is_object());
}

#[tokio::test]
async fn admin_status_reflects_recorded_requests() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id":"x","type":"message","role":"assistant","content":[],
            "model":"claude-3-5-sonnet-20241022","stop_reason":"end_turn",
            "usage":{"input_tokens":1,"output_tokens":1,
                    "cache_creation_input_tokens":0,"cache_read_input_tokens":0}
        })))
        .mount(&upstream)
        .await;
    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;

    reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let body: serde_json::Value = reqwest::Client::new()
        .get(format!("http://{proxy_addr}/admin/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["total_requests"], 1);
    assert_eq!(body["requests_by_status"]["completed"], 1);
}

#[tokio::test]
async fn admin_recent_returns_request_rows() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id":"x","type":"message","role":"assistant","content":[],
            "model":"claude-3-5-sonnet-20241022","stop_reason":"end_turn",
            "usage":{"input_tokens":42,"output_tokens":7,
                    "cache_creation_input_tokens":0,"cache_read_input_tokens":0}
        })))
        .mount(&upstream)
        .await;
    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;

    reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let body: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "http://{proxy_addr}/admin/requests/recent?limit=10"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["model"], "claude-3-5-sonnet-20241022");
    assert_eq!(items[0]["status"], "completed");
    assert_eq!(items[0]["input_tokens"], 42);
    assert_eq!(items[0]["output_tokens"], 7);
}

#[tokio::test]
async fn admin_config_get_returns_empty_dummy_config() {
    let upstream = MockServer::start().await;
    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;
    let body: serde_json::Value = reqwest::Client::new()
        .get(format!("http://{proxy_addr}/admin/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["credentials"].as_array().unwrap().len(), 0);
    assert_eq!(body["models"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn admin_config_put_saves_to_db_and_replaces_in_memory() {
    // Build a proxy with DB-backed config storage.
    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let local_user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let conn = Arc::new(Mutex::new(conn));
    let repo = Arc::new(SqliteRequestLogRepository::new(conn));
    let upstream = MockServer::start().await;

    let provider: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
        "anthropic".to_string(),
        Some(upstream.uri()),
        None,
        AuthHeader::Passthrough,
        Quirks::none(),
        reqwest::Client::new(),
    ));
    let request_log: Arc<dyn RequestLogPort> = repo.clone();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pricing: Arc<dyn PricingRepository> = Arc::new(NullPricing);
    let use_case = Arc::new(HandleMessages::new(
        provider,
        request_log,
        pricing,
        clock,
        local_user_id,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let admin = dummy_admin_state(repo);
    let app = proxy::frameworks::build_router(use_case, admin);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Send a valid config payload.
    let payload = serde_json::json!({
        "port": 9090,
        "credentials": [{
            "name": "anthropic",
            "kind": "anthropic",
            "auth": {"type": "api_key", "value": "sk-test"},
            "anthropic_base_url": "https://api.anthropic.com",
        }],
        "models": [{
            "name": "*",
            "targets": [{"credential": "anthropic", "model": "*"}],
        }],
    });
    let resp = reqwest::Client::new()
        .put(format!("http://{addr}/admin/config"))
        .header("content-type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // GET reflects the in-memory update.
    let body: serde_json::Value = reqwest::Client::new()
        .get(format!("http://{addr}/admin/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["port"], 9090);
    assert_eq!(body["credentials"][0]["name"], "anthropic");
    assert_eq!(body["models"][0]["targets"][0]["credential"], "anthropic");
}

#[tokio::test]
async fn admin_test_credential_returns_failure_for_unknown_credential() {
    let upstream = MockServer::start().await;
    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .post(format!(
            "http://{proxy_addr}/admin/credentials/nonexistent/test"
        ))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-haiku-latest"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["success"], false);
    assert!(body["error"].as_str().unwrap().contains("nonexistent"));
}

#[tokio::test]
async fn admin_config_put_hot_reloads_routing_to_new_upstream() {
    use proxy::adapters::providers::{LiveProvider, build_from_config};
    use proxy::adapters::storage::db_config::DbConfigRepository;
    use proxy::application::ports::{ConfigRepository, Provider};
    use proxy::application::use_cases::{
        CompleteAnthropicOAuth, CompleteOpenAiOAuth, GetConfig, GetQuotaStatus, GetRecentRequests,
        GetStatus, GetUsageSummary, StartAnthropicOAuth, StartOpenAiOAuth, TestCredential,
        UpdateConfig,
    };
    use proxy::config::{
        AuthConfig, Config, CredentialConfig, ModelEntry, ModelTarget, ProviderKind, ProviderMode,
        RoutingStrategy, ThinkingLevel,
    };
    use std::sync::RwLock;

    let upstream_a = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id":"a","type":"message","role":"assistant","content":[],
            "model":"claude-3-5-sonnet-20241022","stop_reason":"end_turn",
            "usage":{"input_tokens":1,"output_tokens":1,
                    "cache_creation_input_tokens":0,"cache_read_input_tokens":0}
        })))
        .mount(&upstream_a)
        .await;

    let upstream_b = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id":"b","type":"message","role":"assistant","content":[],
            "model":"claude-3-5-sonnet-20241022","stop_reason":"end_turn",
            "usage":{"input_tokens":1,"output_tokens":1,
                    "cache_creation_input_tokens":0,"cache_read_input_tokens":0}
        })))
        .mount(&upstream_b)
        .await;

    // Custom proxy setup that wires the LiveProvider end-to-end.
    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let local_user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let conn = Arc::new(Mutex::new(conn));
    let repo = Arc::new(SqliteRequestLogRepository::new(conn));

    let cfg = Config {
        port: 0,
        proxy_db: std::path::PathBuf::new(),
        pricing_db: std::path::PathBuf::new(),
        credentials: vec![CredentialConfig {
            name: "anthropic".into(),
            kind: ProviderKind::Anthropic,
            auth: AuthConfig::Passthrough,
            anthropic_base_url: Some(upstream_a.uri()),
            openai_base_url: None,
            thinking_mode: proxy::config::ThinkingMode::SplitOnly,
            format_mode: proxy::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
        }],
        models: vec![ModelEntry {
            name: "*".into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![ModelTarget {
                credential: "anthropic".into(),
                model: "*".into(),
                thinking_level: ThinkingLevel::Unset,
                thinking_force: false,
                format: None,
            }],
        }],
        affinity: Default::default(),
        quota: Vec::new(),
        router: Default::default(),
    };

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let _tmp_path = std::env::temp_dir().join(format!("cli-router-reload-{nanos}.db"));

    let http = reqwest::Client::new();
    let quota: Arc<dyn proxy::application::ports::QuotaPort> =
        Arc::new(proxy::adapters::quota::NoopQuota);
    let live = Arc::new(LiveProvider::new(
        build_from_config(&cfg, http.clone(), quota.clone()).unwrap(),
        quota,
    ));
    let cfg_lock = Arc::new(RwLock::new(cfg));

    let provider: Arc<dyn Provider> = live.clone();
    let request_log: Arc<dyn RequestLogPort> = repo.clone();
    let read: Arc<dyn proxy::application::ports::RequestLogReadPort> = repo;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pricing: Arc<dyn PricingRepository> = Arc::new(NullPricing);
    let use_case = Arc::new(HandleMessages::new(
        provider,
        request_log,
        pricing,
        clock,
        local_user_id,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    ));
    let oauth_sessions = Arc::new(proxy::adapters::oauth::OAuthSessionStore::new());

    // In-memory DB for config storage in tests
    let config_conn = Connection::open_in_memory().unwrap();
    ensure_current(&config_conn).unwrap();
    let config_repo: Arc<dyn ConfigRepository> =
        Arc::new(DbConfigRepository::new(config_conn, ":memory:".to_string()));

    let admin = proxy::frameworks::AdminState {
        get_status: Arc::new(GetStatus::new(read.clone(), 0, cfg_lock.clone(), false)),
        get_config: Arc::new(GetConfig::new(cfg_lock.clone())),
        get_recent: Arc::new(GetRecentRequests::new(read.clone())),
        update_config: Arc::new(UpdateConfig::new(
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
            http.clone(),
        )),
        get_credential_kinds: Arc::new(proxy::application::use_cases::GetCredentialKinds::new()),
        patch_config: Arc::new(proxy::application::use_cases::PatchConfig::new(
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
            http.clone(),
        )),
        test_credential: Arc::new(TestCredential::new(cfg_lock.clone(), http.clone())),
        start_oauth: Arc::new(StartAnthropicOAuth::new(oauth_sessions.clone())),
        complete_oauth: Arc::new(CompleteAnthropicOAuth::new(
            oauth_sessions,
            http.clone(),
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        start_openai_oauth: {
            use proxy::adapters::oauth::openai::OAuthSessionStore as OpenAiSessionStore;
            Arc::new(StartOpenAiOAuth::new(Arc::new(OpenAiSessionStore::new())))
        },
        start_muse_login: Arc::new(proxy::application::use_cases::StartMuseLogin::new(
            Arc::new(proxy::adapters::oauth::muse::MuseSessionStore::new()),
            Default::default(),
            http.clone(),
        )),
        complete_muse_login: Arc::new(proxy::application::use_cases::CompleteMuseLogin::new(
            Arc::new(proxy::adapters::oauth::muse::MuseSessionStore::new()),
            Default::default(),
            http.clone(),
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        complete_openai_oauth: {
            use proxy::adapters::oauth::openai::OAuthSessionStore as OpenAiSessionStore;
            Arc::new(CompleteOpenAiOAuth::new(
                Arc::new(OpenAiSessionStore::new()),
                http,
                cfg_lock,
                config_repo,
                live,
            ))
        },
        usage_summary: Arc::new(GetUsageSummary::new(read.clone())),
        quota_status: Arc::new(GetQuotaStatus::new(Arc::new(
            proxy::adapters::quota::InMemoryQuota::new(vec![]),
        ))),
        account_usage: Arc::new(proxy::application::use_cases::admin::GetAccountUsage::new(
            Arc::new(std::collections::HashMap::new()),
            read.clone(),
        )),
        metrics: Arc::new(proxy::adapters::metrics::Metrics::new()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = proxy::frameworks::build_router(use_case, admin);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Initial request goes to upstream A.
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(upstream_a.received_requests().await.unwrap().len(), 1);
    assert_eq!(upstream_b.received_requests().await.unwrap().len(), 0);

    // PUT new config that swings the provider's base_url to upstream B.
    let new_payload = serde_json::json!({
        "port": 8787,
        "credentials": [{
            "name": "anthropic",
            "kind": "anthropic",
            "auth": {"type": "passthrough"},
            "anthropic_base_url": upstream_b.uri(),
        }],
        "models": [{
            "name": "*",
            "targets": [{"credential": "anthropic", "model": "*"}],
        }],
    });
    let resp = reqwest::Client::new()
        .put(format!("http://{addr}/admin/config"))
        .header("content-type", "application/json")
        .body(new_payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // The very next request should hit upstream B without restarting.
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(upstream_a.received_requests().await.unwrap().len(), 1);
    assert_eq!(upstream_b.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn buffered_request_forwards_and_records_usage() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{"type":"text","text":"hi"}],
            "model": "claude-3-5-sonnet-20241022",
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 50, "output_tokens": 7,
                      "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
        })))
        .mount(&upstream)
        .await;

    let (proxy_addr, conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["id"], "msg_1");

    // Allow async write to land.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let c = conn.lock().unwrap();
    let (status, input, output): (String, i64, i64) = c
        .query_row(
            "SELECT status, input_tokens, output_tokens FROM requests LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "completed");
    assert_eq!(input, 50);
    assert_eq!(output, 7);
}

#[tokio::test]
async fn streaming_request_forwards_chunks_and_records_usage() {
    let upstream = MockServer::start().await;
    let sse_body = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"x\",\"usage\":{\"input_tokens\":12,\"output_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"hi\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":34}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&upstream)
        .await;

    let (proxy_addr, conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":true,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let received = resp.text().await.unwrap();
    assert!(received.contains("message_stop"), "stream body forwarded");

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let c = conn.lock().unwrap();
    let (status, input, output): (String, i64, i64) = c
        .query_row(
            "SELECT status, input_tokens, output_tokens FROM requests LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "completed");
    assert_eq!(input, 12);
    assert_eq!(output, 34);
}

#[tokio::test]
async fn client_accept_encoding_is_replaced_with_identity_upstream() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "msg_1", "usage": {"input_tokens": 1, "output_tokens": 1}
        })))
        .mount(&upstream)
        .await;

    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;
    reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .header("accept-encoding", "gzip, deflate, br")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();

    let reqs = upstream.received_requests().await.unwrap();
    let sent = reqs[0].headers.get("accept-encoding");
    assert_eq!(
        sent.map(|v| v.to_str().unwrap()),
        Some("identity"),
        "proxy must ask upstream for an uncompressed body — it parses and rewrites the payload"
    );
}

#[tokio::test]
async fn upstream_content_encoding_is_not_forwarded_to_client() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-encoding", "br")
                .set_body_json(serde_json::json!({
                    "id": "msg_1", "usage": {"input_tokens": 1, "output_tokens": 1}
                })),
        )
        .mount(&upstream)
        .await;

    let (proxy_addr, _conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 200);
    assert!(
        resp.headers().get("content-encoding").is_none(),
        "the proxy hands back an identity-encoded body, so it must not claim a content coding"
    );
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["id"], "msg_1");
}

#[tokio::test]
async fn upstream_error_is_forwarded_and_row_is_marked_errored() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
            "error": {"type":"authentication_error","message":"invalid x-api-key"}
        })))
        .mount(&upstream)
        .await;

    let (proxy_addr, conn) = start_proxy(upstream.uri()).await;
    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"claude-3-5-sonnet-20241022","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let c = conn.lock().unwrap();
    let status: String = c
        .query_row("SELECT status FROM requests LIMIT 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "errored");
}

async fn start_routing_proxy(rules: Vec<(&'static str, String, Vec<String>)>) -> SocketAddr {
    use proxy::adapters::providers::RoutingProvider;
    use proxy::adapters::providers::routing::TargetSpec;

    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let local_user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let conn = Arc::new(Mutex::new(conn));
    let http = reqwest::Client::new();

    use std::collections::HashMap;
    let mut leaves: HashMap<String, Arc<dyn Provider>> = HashMap::new();
    for (_, primary_url, fallback_urls) in &rules {
        if !leaves.contains_key(primary_url) {
            // Naming the leaf provider by its base URL keeps the helper terse.
            // All mock servers in these routing tests respond to /v1/messages (Anthropic format).
            let leaf: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
                "anthropic".to_string(),
                Some(primary_url.clone()),
                None,
                AuthHeader::Passthrough,
                Quirks::none(),
                http.clone(),
            ));
            leaves.insert(primary_url.clone(), leaf);
        }
        for u in fallback_urls {
            if !leaves.contains_key(u) {
                // Fallbacks also point at Anthropic-format mocks in these tests.
                let leaf: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
                    "anthropic".to_string(),
                    Some(u.clone()),
                    None,
                    AuthHeader::Passthrough,
                    Quirks::none(),
                    http.clone(),
                ));
                leaves.insert(u.clone(), leaf);
            }
        }
    }

    let mut builder = RoutingProvider::builder();
    for (pattern, primary_url, fallback_urls) in &rules {
        let targets = std::iter::once(primary_url)
            .chain(fallback_urls)
            .map(|u| {
                let leaf = leaves.get(u).unwrap().clone();
                TargetSpec {
                    id: leaf.name().to_string(),
                    leaf,
                    model: None,
                    settings: Default::default(),
                }
            })
            .collect();
        builder = builder
            .wildcard_model(pattern, proxy::config::RoutingStrategy::Failover, targets)
            .unwrap();
    }
    let provider: Arc<dyn Provider> = Arc::new(builder.build());

    let repo = Arc::new(SqliteRequestLogRepository::new(conn.clone()));
    let request_log: Arc<dyn RequestLogPort> = repo.clone();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pricing: Arc<dyn PricingRepository> = Arc::new(NullPricing);

    let use_case = Arc::new(HandleMessages::new(
        provider,
        request_log,
        pricing,
        clock,
        local_user_id,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = proxy::frameworks::build_router(use_case, dummy_admin_state(repo));
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn ok_response_for(model: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "id": "msg_x",
        "type": "message",
        "role": "assistant",
        "content": [{"type":"text","text":"hi"}],
        "model": model,
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1,
                  "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
    }))
}

#[tokio::test]
async fn routing_dispatches_glm_models_to_zai_upstream() {
    let zai = MockServer::start().await;
    let anthropic = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ok_response_for("glm-4.6"))
        .mount(&zai)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ok_response_for("claude-3-5-sonnet"))
        .mount(&anthropic)
        .await;

    let proxy_addr = start_routing_proxy(vec![
        ("glm-*", zai.uri(), vec![]),
        ("claude-*", anthropic.uri(), vec![]),
    ])
    .await;

    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"glm-4.6","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["model"], "glm-4.6");
    // Confirm the zai upstream actually received the call (anthropic did not).
    assert_eq!(zai.received_requests().await.unwrap().len(), 1);
    assert_eq!(anthropic.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn routing_falls_back_on_5xx_to_next_provider() {
    let primary = MockServer::start().await;
    let fallback = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(503).set_body_string("upstream down"))
        .mount(&primary)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ok_response_for("glm-4.6"))
        .mount(&fallback)
        .await;

    let proxy_addr = start_routing_proxy(vec![("*", primary.uri(), vec![fallback.uri()])]).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header("content-type", "application/json")
        .body(r#"{"model":"anything","stream":false,"messages":[]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["model"], "glm-4.6");
    assert_eq!(primary.received_requests().await.unwrap().len(), 1);
    assert_eq!(fallback.received_requests().await.unwrap().len(), 1);
}

// ---------------------------------------------------------------------------
// OpenCode Go: per-model wire format from the model list
// ---------------------------------------------------------------------------

/// Route through an OpenCode Go credential (both bases on the mock server)
/// whose model list is the kind's suggested entries — each forcing its wire
/// format — followed by a `*` passthrough with no forced format.
fn opencode_go_router(server: &MockServer) -> Arc<dyn Provider> {
    use proxy::adapters::providers::build_from_model_list;
    use proxy::adapters::providers::upstream::suggested_models;
    use proxy::config::{
        AuthConfig, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
        ProviderMode, RoutingStrategy, ThinkingLevel, ThinkingMode, WireFormat,
    };

    let credential = CredentialConfig {
        name: "go".into(),
        mode: ProviderMode::Enabled,
        kind: ProviderKind::OpencodeGo,
        auth: AuthConfig::ApiKey {
            value: "secret".into(),
        },
        anthropic_base_url: Some(format!("{}/zen/go", server.uri())),
        openai_base_url: Some(format!("{}/zen/go/v1", server.uri())),
        format_mode: FormatMode::Both,
        thinking_mode: ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    };
    let entry = |name: &str, format: Option<WireFormat>| ModelEntry {
        name: name.into(),
        strategy: RoutingStrategy::Failover,
        targets: vec![ModelTarget {
            credential: "go".into(),
            model: "*".into(),
            thinking_level: ThinkingLevel::Unset,
            thinking_force: false,
            format,
        }],
    };
    let mut models: Vec<ModelEntry> = suggested_models(ProviderKind::OpencodeGo)
        .iter()
        .map(|(name, format)| entry(name, Some(*format)))
        .collect();
    models.push(entry("*", None));
    build_from_model_list(
        &[credential],
        &models,
        &Default::default(),
        Default::default(),
        reqwest::Client::new(),
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    )
    .unwrap()
}

#[tokio::test]
async fn opencode_go_routes_a_responses_model_to_the_responses_endpoint() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::ports::UpstreamResponse;

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "resp_1",
            "model": "grok-4.5",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "hello"}]
            }],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = opencode_go_router(&server);

    let body = Bytes::from(
        r#"{"model":"grok-4.5","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = provider
        .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
        .await
        .unwrap();

    let UpstreamResponse::Buffered { status, body, .. } = resp else {
        panic!("expected a buffered response");
    };
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["object"], "chat.completion");
    assert_eq!(v["choices"][0]["message"]["content"], "hello");
}

/// The `/messages` third of the endpoint table: an `anthropic`-format model
/// must land on `{base}/zen/go/v1/messages` — a different base from the other
/// two endpoints, which is exactly the wiring most likely to be typo'd. An
/// OpenAI client proves the forced format, not the client's, picks the URL.
#[tokio::test]
async fn opencode_go_routes_an_anthropic_model_to_the_messages_endpoint() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::ports::UpstreamResponse;

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "minimax-m2",
            "content": [{"type": "text", "text": "hi"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 1}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = opencode_go_router(&server);

    let body = Bytes::from(
        r#"{"model":"minimax-m2","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = provider
        .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
        .await
        .unwrap();

    let UpstreamResponse::Buffered { status, body, .. } = resp else {
        panic!("expected a buffered response");
    };
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    // Translated back to the OpenAI client's shape.
    assert_eq!(v["object"], "chat.completion");
    // `expect(1)` on the mock asserts /zen/go/v1/messages was the URL hit.
}

/// Design assumption #1: one API key authenticates all three endpoints, but
/// with a different header on each. `auth_for_openai` converts `ApiKey` →
/// `Bearer` for the OpenAI-shaped endpoints, including `/responses`. Get any
/// of these wrong and 100% of requests to that endpoint fail on auth.
#[tokio::test]
async fn one_api_key_authenticates_all_three_endpoints() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::ports::UpstreamResponse;

    let server = MockServer::start().await;

    // Anthropic endpoint: x-api-key, verbatim.
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/messages"))
        .and(matchers::header("x-api-key", "secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "msg_1", "type": "message", "role": "assistant",
            "model": "minimax-m2", "content": []
        })))
        .expect(1)
        .mount(&server)
        .await;

    // Chat Completions: Authorization: Bearer.
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/chat/completions"))
        .and(matchers::header("authorization", "Bearer secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "chatcmpl_1", "object": "chat.completion", "choices": []
        })))
        .expect(1)
        .mount(&server)
        .await;

    // Responses: Authorization: Bearer, via the same ApiKey → Bearer hop.
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/responses"))
        .and(matchers::header("authorization", "Bearer secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "resp_1", "model": "grok-4.5",
            "output": [], "usage": {"input_tokens": 1, "output_tokens": 1}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = opencode_go_router(&server);

    let anthropic_body = Bytes::from(r#"{"model":"minimax-m2","stream":false,"messages":[]}"#);
    let status = match provider
        .forward("/v1/messages", &HeaderMap::new(), anthropic_body, false)
        .await
        .unwrap()
    {
        UpstreamResponse::Buffered { status, .. } => status,
        _ => panic!("expected buffered"),
    };
    assert_eq!(status, 200, "/messages must send x-api-key");

    let chat_body = Bytes::from(r#"{"model":"kimi-k3","stream":false,"messages":[]}"#);
    let status = match provider
        .forward_openai("/chat/completions", &HeaderMap::new(), chat_body, false)
        .await
        .unwrap()
    {
        UpstreamResponse::Buffered { status, .. } => status,
        _ => panic!("expected buffered"),
    };
    assert_eq!(
        status, 200,
        "/chat/completions must send Authorization: Bearer"
    );

    let responses_body = Bytes::from(r#"{"model":"grok-4.5","stream":false,"messages":[]}"#);
    let status = match provider
        .forward_openai(
            "/chat/completions",
            &HeaderMap::new(),
            responses_body,
            false,
        )
        .await
        .unwrap()
    {
        UpstreamResponse::Buffered { status, .. } => status,
        _ => panic!("expected buffered"),
    };
    assert_eq!(status, 200, "/responses must send Authorization: Bearer");
}

#[tokio::test]
async fn opencode_go_routes_an_unlisted_model_to_chat_completions() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::ports::UpstreamResponse;

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "chatcmpl_1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hi"},
                "finish_reason": "stop"
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = opencode_go_router(&server);

    let body = Bytes::from(
        r#"{"model":"kimi-k3","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = provider
        .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
        .await
        .unwrap();

    let UpstreamResponse::Buffered { status, body, .. } = resp else {
        panic!("expected a buffered response");
    };
    assert_eq!(status, 200);
    // Untranslated passthrough: the upstream body arrives verbatim.
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["id"], "chatcmpl_1");
    // `expect(1)` on the mock asserts /chat/completions was the endpoint hit.
}

#[tokio::test]
async fn anthropic_client_reaches_a_responses_model() {
    // Both hops compose: routing translates A→O, the provider then
    // translates O→Responses.
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::ports::UpstreamResponse;

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "resp_2",
            "model": "grok-4.5",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "hello"}]
            }],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let router = opencode_go_router(&server);

    let body = Bytes::from(
        r#"{"model":"grok-4.5","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = router
        .forward("/v1/messages", &HeaderMap::new(), body, false)
        .await
        .unwrap();

    let UpstreamResponse::Buffered { status, body, .. } = resp else {
        panic!("expected a buffered response");
    };
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    // Back in Anthropic shape for the client.
    assert_eq!(v["type"], "message");
    assert_eq!(v["content"][0]["text"], "hello");
}

/// `/v1/messages/count_tokens` is a preflight, not a generation. Routing
/// translates the client A→O because `grok-4.5` is OpenAI-only here, but
/// `translate_path` leaves the count_tokens path alone — so it lands in
/// `forward_openai` on a non-chat path. It must never be re-pointed at
/// `/responses`, which would bill a full generation and answer with a
/// translated `chat.completion` where the client expects `{"input_tokens": N}`.
#[tokio::test]
async fn count_tokens_for_a_responses_model_never_reaches_the_responses_endpoint() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use proxy::application::use_cases::CountTokensInput;

    let server = MockServer::start().await;
    // Present but forbidden: any hit here is the bug.
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "resp_billed",
            "model": "grok-4.5",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "billed!"}]
            }],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })))
        .expect(0)
        .mount(&server)
        .await;

    let router = opencode_go_router(&server);

    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let conn = Arc::new(Mutex::new(conn));
    let request_log: Arc<dyn RequestLogPort> = Arc::new(SqliteRequestLogRepository::new(conn));
    let use_case = HandleMessages::new(
        router,
        request_log,
        Arc::new(NullPricing),
        Arc::new(SystemClock),
        1,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    );

    let body = Bytes::from(r#"{"model":"grok-4.5","messages":[{"role":"user","content":"hi"}]}"#);
    let out = use_case
        .count_tokens(CountTokensInput {
            headers: HeaderMap::new(),
            body,
        })
        .await
        .unwrap();

    // The provider has no count_tokens endpoint, so the upstream fails and
    // `HandleMessages` falls back to local estimation — the pre-existing
    // behavior for every OpenAI-only provider.
    let v: serde_json::Value = serde_json::from_slice(&out.body).unwrap();
    assert!(
        v.get("input_tokens").and_then(|t| t.as_u64()).is_some(),
        "client must get a token count, got: {v}"
    );

    let hits = server.received_requests().await.unwrap();
    assert!(
        !hits.iter().any(|r| r.url.path().ends_with("/responses")),
        "count_tokens must never POST /responses, got: {:?}",
        hits.iter().map(|r| r.url.path()).collect::<Vec<_>>()
    );
}

/// The streaming half of the same branch: the Responses SSE stream is wrapped
/// in the translator, so clients (and the usage parser) see
/// `chat.completion.chunk` events.
#[tokio::test]
async fn opencode_go_streams_a_responses_model_as_chat_completion_chunks() {
    use axum::http::HeaderMap;
    use bytes::Bytes;
    use futures::StreamExt;
    use proxy::application::ports::UpstreamResponse;

    let sse = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"model\":\"grok-4.5\",",
        "\"usage\":{\"input_tokens\":3,\"output_tokens\":2,\"total_tokens\":5}}}\n\n",
    );

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/zen/go/v1/responses"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = opencode_go_router(&server);

    let body = Bytes::from(
        r#"{"model":"grok-4.5","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = provider
        .forward_openai("/chat/completions", &HeaderMap::new(), body, true)
        .await
        .unwrap();

    let UpstreamResponse::Streaming { status, body, .. } = resp else {
        panic!("expected a streaming response");
    };
    assert_eq!(status, 200);

    let mut stream = body;
    let mut collected = String::new();
    while let Some(chunk) = stream.next().await {
        collected.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
    }
    assert!(
        collected.contains("chat.completion.chunk"),
        "usage parsing depends on chat.completion.chunk events, got: {collected}"
    );
    assert!(
        collected.contains("\"content\":\"hello\""),
        "text delta should reach the client, got: {collected}"
    );
    assert!(
        collected.contains("\"prompt_tokens\":3"),
        "usage should reach the client, got: {collected}"
    );
}
