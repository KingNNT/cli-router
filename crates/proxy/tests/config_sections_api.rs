//! Integration tests for the section-scoped admin write endpoints.

use std::sync::{Arc, RwLock};

use proxy::adapters::oauth::OAuthSessionStore;
use proxy::adapters::providers::AuthHeader;
use proxy::adapters::providers::LiveProvider;
use proxy::adapters::providers::upstream::{Quirks, UpstreamProvider};
use proxy::adapters::storage::db_config::DbConfigRepository;
use proxy::adapters::storage::{SqliteRequestLogRepository, ensure_current};
use proxy::application::ports::{ConfigRepository, Provider, RequestLogReadPort};
use proxy::application::use_cases::*;
use proxy::config::Config;
use proxy::frameworks::{AdminState, build_admin_router};
use proxy_admin_api::{AuthPayload, ConfigPayload, ProviderPayload, ProviderUpdateRequest};
use serde_json::json;
use std::path::PathBuf;

async fn start() -> String {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let repo = Arc::new(SqliteRequestLogRepository::new(Arc::new(
        std::sync::Mutex::new(conn),
    )));
    let read: Arc<dyn RequestLogReadPort> = repo;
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
        Some("https://api.anthropic.com".to_string()),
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
    let state = AdminState {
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
            live,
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
    let app = build_admin_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let base = format!("http://{addr}");
    let mut seed = get_config(&base).await;
    seed.providers.push(provider("base", "sk-base"));
    seed.routing =
        vec![serde_json::from_value(json!({"match": {"model": "*"}, "provider": "base"})).unwrap()];
    let r = reqwest::Client::new()
        .put(format!("{base}/admin/config"))
        .json(&seed)
        .send()
        .await
        .unwrap();
    let status = r.status();
    assert_eq!(status, 200, "{}", r.text().await.unwrap());
    base
}

fn provider(name: &str, key: &str) -> ProviderPayload {
    serde_json::from_value(json!({
        "name": name,
        "kind": "anthropic",
        "anthropic_base_url": "https://api.example.test",
        "auth": {"type": "api_key", "value": key},
    }))
    .unwrap()
}

async fn get_config(base: &str) -> ConfigPayload {
    reqwest::get(format!("{base}/admin/config"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn create_then_update_then_delete_provider() {
    let base = start().await;
    let c = reqwest::Client::new();

    let r = c
        .post(format!("{base}/admin/providers"))
        .json(&provider("p1", "sk-1"))
        .send()
        .await
        .unwrap();
    let status = r.status();
    let text = r.text().await.unwrap();
    assert_eq!(status, 200, "{text}");
    let cfg: ConfigPayload = serde_json::from_str(&text).unwrap();
    assert_eq!(cfg.providers.len(), 2);
    assert!(cfg.providers.iter().any(|p| p.name == "p1"));

    let mut updated = provider("p1", "sk-2");
    updated.anthropic_base_url = Some("https://example.test".into());
    let r = c
        .put(format!("{base}/admin/providers/p1"))
        .json(&ProviderUpdateRequest {
            provider: updated,
            keep_stored_auth: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cfg: ConfigPayload = r.json().await.unwrap();
    let p1 = cfg.providers.iter().find(|p| p.name == "p1").unwrap();
    assert_eq!(
        p1.anthropic_base_url.as_deref(),
        Some("https://example.test")
    );

    let r = c
        .delete(format!("{base}/admin/providers/p1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cfg: ConfigPayload = r.json().await.unwrap();
    assert_eq!(cfg.providers.len(), 1);
    assert_eq!(cfg.providers[0].name, "base");
}

#[tokio::test]
async fn update_provider_with_keep_stored_auth_preserves_secret() {
    let base = start().await;
    let c = reqwest::Client::new();
    c.post(format!("{base}/admin/providers"))
        .json(&provider("p1", "sk-1"))
        .send()
        .await
        .unwrap();

    let r = c
        .put(format!("{base}/admin/providers/p1"))
        .json(&ProviderUpdateRequest {
            provider: provider("p1", ""),
            keep_stored_auth: true,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);

    let cfg = get_config(&base).await;
    match &cfg.providers.iter().find(|p| p.name == "p1").unwrap().auth {
        AuthPayload::ApiKey { value } => assert_eq!(value, "sk-1"),
        other => panic!("unexpected auth: {other:?}"),
    }
}

#[tokio::test]
async fn put_models_updates_config() {
    let base = start().await;
    let c = reqwest::Client::new();
    let body = json!({"models": [{
        "name": "smart",
        "strategy": "round_robin",
        "targets": [{"provider": "base", "model": "claude-sonnet-4"}]
    }]});
    let r = c
        .put(format!("{base}/admin/models"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    let text = r.text().await.unwrap();
    assert_eq!(status, 200, "{text}");
    let cfg = get_config(&base).await;
    let models = cfg.models.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].name, "smart");
    assert_eq!(models[0].targets[0].model, "claude-sonnet-4");

    let bad = json!({"models": [{"name": "x", "targets": [{"provider": "ghost", "model": "m"}]}]});
    let r = c
        .put(format!("{base}/admin/models"))
        .json(&bad)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("unknown provider 'ghost'"));
}

#[tokio::test]
async fn invalid_routing_glob_returns_400_with_message() {
    let base = start().await;
    let c = reqwest::Client::new();
    let before = get_config(&base).await;

    let body = json!({
        "routing": [{"match": {"model": "["}, "provider": "base"}],
        "affinity": before.affinity,
    });
    let r = c
        .put(format!("{base}/admin/routing"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let err: serde_json::Value = r.json().await.unwrap();
    assert!(!err["error"]["message"].as_str().unwrap().is_empty());

    let after = get_config(&base).await;
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
}

#[tokio::test]
async fn put_admin_config_still_works() {
    let base = start().await;
    let mut cfg = get_config(&base).await;
    cfg.providers.push(provider("p9", "sk-9"));
    let r = reqwest::Client::new()
        .put(format!("{base}/admin/config"))
        .json(&cfg)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(get_config(&base).await.providers.len(), 2);
}

#[tokio::test]
async fn error_envelope_matches_proxy_error_wire_body() {
    let base = start().await;
    let r = reqwest::Client::new()
        .delete(format!("{base}/admin/providers/missing"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let env: proxy_admin_api::ErrorEnvelope = r.json().await.unwrap();
    assert_eq!(env.error.r#type, "bad_request");
    assert!(env.error.message.is_some_and(|m| !m.is_empty()));
}

#[tokio::test]
async fn provider_kinds_lists_every_kind() {
    let base = start().await;
    let r = reqwest::get(format!("{base}/admin/provider-kinds"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let body: proxy_admin_api::ProviderKindsResponse = r.json().await.unwrap();
    assert_eq!(body.kinds.len(), 9);
}
