//! Integration tests for the loopback Host guard on the admin router.
//! Uses raw TCP writes so the `Host` header can be set freely.

use std::sync::{Arc, Mutex, RwLock};

use proxy::adapters::oauth::OAuthSessionStore;
use proxy::adapters::providers::upstream::{Quirks, UpstreamProvider};
use proxy::adapters::providers::{AuthHeader, LiveProvider};
use proxy::adapters::storage::db_config::DbConfigRepository;
use proxy::adapters::storage::{SqliteRequestLogRepository, ensure_current};
use proxy::application::ports::{ConfigRepository, Provider, RequestLogPort, RequestLogReadPort};
use proxy::application::use_cases::*;
use proxy::config::Config;
use proxy::frameworks::{AdminState, build_router};
use shared::adapters::clock::SystemClock;
use shared::application::ports::{Clock, PricingRepository};
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

async fn start() -> std::net::SocketAddr {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let user_id: i64 = conn
        .query_row("SELECT id FROM users WHERE external_id='local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let repo = Arc::new(SqliteRequestLogRepository::new(Arc::new(Mutex::new(conn))));
    let read: Arc<dyn RequestLogReadPort> = repo.clone();
    let cfg = Arc::new(RwLock::new(Config {
        port: 0,
        proxy_db: PathBuf::new(),
        pricing_db: PathBuf::new(),
        providers: vec![],
        routing: vec![],
        affinity: Default::default(),
        quota: Vec::new(),
        models: vec![],
        router: Default::default(),
    }));
    let http = reqwest::Client::new();
    let stub: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
        "anthropic".to_string(),
        Some("http://127.0.0.1:1".to_string()),
        None,
        AuthHeader::Passthrough,
        Quirks::none(),
        http.clone(),
    ));
    let live = Arc::new(LiveProvider::new(
        stub,
        Arc::new(proxy::adapters::quota::NoopQuota),
    ));
    let config_conn = rusqlite::Connection::open_in_memory().unwrap();
    ensure_current(&config_conn).unwrap();
    let repo_cfg: Arc<dyn ConfigRepository> =
        Arc::new(DbConfigRepository::new(config_conn, ":memory:".to_string()));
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
        get_provider_kinds: Arc::new(GetProviderKinds::new()),
        patch_config: Arc::new(PatchConfig::new(
            cfg.clone(),
            repo_cfg.clone(),
            live.clone(),
            http.clone(),
        )),
        test_provider: Arc::new(TestProvider::new(cfg.clone(), http.clone())),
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
            cfg,
            repo_cfg,
            live.clone(),
        )),
        usage_summary: Arc::new(GetUsageSummary::new(read.clone())),
        quota_status: Arc::new(GetQuotaStatus::new(Arc::new(
            proxy::adapters::quota::InMemoryQuota::new(vec![]),
        ))),
        account_usage: Arc::new(GetAccountUsage::new(
            Arc::new(std::collections::HashMap::new()),
            read,
        )),
        metrics: Arc::new(proxy::adapters::metrics::Metrics::new()),
    };
    let request_log: Arc<dyn RequestLogPort> = repo;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pricing: Arc<dyn PricingRepository> = Arc::new(NullPricing);
    let use_case = Arc::new(HandleMessages::new(
        live,
        request_log,
        pricing,
        clock,
        user_id,
        Arc::new(proxy::adapters::quota::InMemoryQuota::new(vec![])),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(use_case, admin);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

/// Send raw bytes as an HTTP/1.1 request; return (status, body).
async fn raw(addr: std::net::SocketAddr, request: &str) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

async fn status_with_host(addr: std::net::SocketAddr, method: &str, path: &str, host: &str) -> u16 {
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    raw(addr, &req).await.0
}

#[tokio::test]
async fn admin_rejects_foreign_host() {
    let addr = start().await;
    let req = "GET /admin/status HTTP/1.1\r\nHost: evil.com\r\nConnection: close\r\n\r\n";
    let (status, body) = raw(addr, req).await;
    assert_eq!(status, 403);
    assert_eq!(body, "forbidden host");
}

#[tokio::test]
async fn admin_allows_tunnel_host() {
    let addr = start().await;
    assert_eq!(
        status_with_host(addr, "GET", "/admin/status", "localhost:9000").await,
        200
    );
}

#[tokio::test]
async fn data_path_not_guarded() {
    let addr = start().await;
    assert_ne!(
        status_with_host(addr, "POST", "/v1/messages", "evil.com").await,
        403
    );
}

#[tokio::test]
async fn missing_host_is_rejected() {
    let addr = start().await;
    let (status, _) = raw(addr, "GET /admin/status HTTP/1.0\r\n\r\n").await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn duplicate_host_is_rejected() {
    let addr = start().await;
    let req = "GET /admin/status HTTP/1.1\r\nHost: localhost\r\nHost: evil.com\r\nConnection: close\r\n\r\n";
    assert_eq!(raw(addr, req).await.0, 403);
}

#[tokio::test]
async fn absolute_form_foreign_authority_is_rejected() {
    let addr = start().await;
    let req =
        "GET http://evil.com/admin/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    assert_eq!(raw(addr, req).await.0, 403);
}
