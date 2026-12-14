//! Integration tests for the section-scoped admin write endpoints:
//! `/admin/credentials*`, `/admin/models`, `/admin/settings`.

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
use proxy_admin_api::{AuthPayload, ConfigPayload, CredentialPayload, CredentialUpdateRequest};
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
        credentials: vec![],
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
    seed.credentials.push(credential("base", "sk-base"));
    seed.models = vec![model("*", "base")];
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

fn credential(name: &str, key: &str) -> CredentialPayload {
    serde_json::from_value(json!({
        "name": name,
        "kind": "anthropic",
        "anthropic_base_url": "https://api.example.test",
        "auth": {"type": "api_key", "value": key},
    }))
    .unwrap()
}

fn model(name: &str, credential: &str) -> proxy_admin_api::ModelEntryPayload {
    serde_json::from_value(json!({
        "name": name,
        "targets": [{"credential": credential, "model": "*"}],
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
async fn create_then_update_then_delete_credential() {
    let base = start().await;
    let c = reqwest::Client::new();

    let r = c
        .post(format!("{base}/admin/credentials"))
        .json(&credential("p1", "sk-1"))
        .send()
        .await
        .unwrap();
    let status = r.status();
    let text = r.text().await.unwrap();
    assert_eq!(status, 200, "{text}");
    let cfg: ConfigPayload = serde_json::from_str(&text).unwrap();
    assert_eq!(cfg.credentials.len(), 2);
    assert!(cfg.credentials.iter().any(|p| p.name == "p1"));

    let mut updated = credential("p1", "sk-2");
    updated.anthropic_base_url = Some("https://example.test".into());
    let r = c
        .put(format!("{base}/admin/credentials/p1"))
        .json(&CredentialUpdateRequest {
            credential: updated,
            keep_stored_auth: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cfg: ConfigPayload = r.json().await.unwrap();
    let p1 = cfg.credentials.iter().find(|p| p.name == "p1").unwrap();
    assert_eq!(
        p1.anthropic_base_url.as_deref(),
        Some("https://example.test")
    );

    let r = c
        .delete(format!("{base}/admin/credentials/p1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cfg: ConfigPayload = r.json().await.unwrap();
    assert_eq!(cfg.credentials.len(), 1);
    assert_eq!(cfg.credentials[0].name, "base");
}

#[tokio::test]
async fn creating_a_duplicate_credential_returns_409() {
    let base = start().await;
    let r = reqwest::Client::new()
        .post(format!("{base}/admin/credentials"))
        .json(&credential("base", "sk-dup"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["error"]["type"], "conflict");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("credential 'base' already exists")
    );
    assert_eq!(get_config(&base).await.credentials.len(), 1);
}

#[tokio::test]
async fn update_credential_with_keep_stored_auth_preserves_secret() {
    let base = start().await;
    let c = reqwest::Client::new();
    c.post(format!("{base}/admin/credentials"))
        .json(&credential("p1", "sk-1"))
        .send()
        .await
        .unwrap();

    let r = c
        .put(format!("{base}/admin/credentials/p1"))
        .json(&CredentialUpdateRequest {
            credential: credential("p1", ""),
            keep_stored_auth: true,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);

    let cfg = get_config(&base).await;
    match &cfg
        .credentials
        .iter()
        .find(|p| p.name == "p1")
        .unwrap()
        .auth
    {
        AuthPayload::ApiKey { value } => assert_eq!(value, "sk-1"),
        other => panic!("unexpected auth: {other:?}"),
    }
}

/// Deleting a credential that a model target or a quota rule still names
/// is refused with 409, and the message lists every offender.
#[tokio::test]
async fn deleting_a_credential_in_use_returns_409_listing_the_offenders() {
    let base = start().await;
    let c = reqwest::Client::new();
    let body = json!({"quota": [{"provider": "base", "window": "1h", "max_requests": 5}]});
    let r = c
        .put(format!("{base}/admin/quota"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());

    let r = c
        .delete(format!("{base}/admin/credentials/base"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let env: proxy_admin_api::ErrorEnvelope = r.json().await.unwrap();
    assert_eq!(env.error.r#type, "conflict");
    let msg = env.error.message.unwrap();
    assert!(msg.contains("model '*'"), "{msg}");
    assert!(msg.contains("quota rule 0"), "{msg}");
    assert_eq!(get_config(&base).await.credentials.len(), 1);
}

/// Renaming a credential that model targets name would orphan them; the
/// rename is refused with 409 instead of rewriting the model list.
#[tokio::test]
async fn renaming_a_credential_in_use_returns_409() {
    let base = start().await;
    let r = reqwest::Client::new()
        .put(format!("{base}/admin/credentials/base"))
        .json(&CredentialUpdateRequest {
            credential: credential("renamed", "sk-base"),
            keep_stored_auth: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let env: proxy_admin_api::ErrorEnvelope = r.json().await.unwrap();
    assert!(env.error.message.unwrap().contains("model '*'"));
    assert_eq!(get_config(&base).await.credentials[0].name, "base");
}

#[tokio::test]
async fn renaming_an_unused_credential_succeeds() {
    let base = start().await;
    let c = reqwest::Client::new();
    c.post(format!("{base}/admin/credentials"))
        .json(&credential("p1", "sk-1"))
        .send()
        .await
        .unwrap();
    let r = c
        .put(format!("{base}/admin/credentials/p1"))
        .json(&CredentialUpdateRequest {
            credential: credential("p2", "sk-1"),
            keep_stored_auth: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let names: Vec<String> = get_config(&base)
        .await
        .credentials
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["base", "p2"]);
}

#[tokio::test]
async fn renaming_a_credential_onto_an_existing_name_returns_409() {
    let base = start().await;
    let c = reqwest::Client::new();
    c.post(format!("{base}/admin/credentials"))
        .json(&credential("p1", "sk-1"))
        .send()
        .await
        .unwrap();
    let r = c
        .put(format!("{base}/admin/credentials/p1"))
        .json(&CredentialUpdateRequest {
            credential: credential("base", "sk-1"),
            keep_stored_auth: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["error"]["type"], "conflict");
    let names: Vec<String> = get_config(&base)
        .await
        .credentials
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["base", "p1"], "nothing was renamed");
}

#[tokio::test]
async fn put_models_replaces_the_model_list() {
    let base = start().await;
    let c = reqwest::Client::new();
    let body = json!({"models": [{
        "name": "smart",
        "strategy": "round_robin",
        "targets": [{"credential": "base", "model": "claude-sonnet-4", "format": "anthropic"}]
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
    assert_eq!(cfg.models.len(), 1);
    assert_eq!(cfg.models[0].name, "smart");
    assert_eq!(cfg.models[0].targets[0].model, "claude-sonnet-4");
    assert_eq!(
        cfg.models[0].targets[0].format.as_deref(),
        Some("anthropic")
    );

    let bad =
        json!({"models": [{"name": "x", "targets": [{"credential": "ghost", "model": "m"}]}]});
    let r = c
        .put(format!("{base}/admin/models"))
        .json(&bad)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert!(
        r.text()
            .await
            .unwrap()
            .contains("unknown credential 'ghost'")
    );
}

#[tokio::test]
async fn invalid_model_glob_returns_400_and_keeps_the_config() {
    let base = start().await;
    let c = reqwest::Client::new();
    let before = get_config(&base).await;

    let body =
        json!({"models": [{"name": "[", "targets": [{"credential": "base", "model": "*"}]}]});
    let r = c
        .put(format!("{base}/admin/models"))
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
async fn put_settings_updates_router_and_affinity() {
    let base = start().await;
    let r = reqwest::Client::new()
        .put(format!("{base}/admin/settings"))
        .json(&json!({
            "port": 0,
            "router": {"num_retries": 2, "request_timeout_secs": 30},
            "affinity": {"enabled": false, "headers": ["x-a"]},
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let cfg = get_config(&base).await;
    assert_eq!(cfg.router.num_retries, 2);
    assert_eq!(cfg.router.request_timeout_secs, Some(30));
    assert!(!cfg.affinity.enabled);
    assert_eq!(cfg.affinity.headers, ["x-a"]);
}

#[tokio::test]
async fn removed_routes_are_gone() {
    let base = start().await;
    let c = reqwest::Client::new();
    let r = c
        .put(format!("{base}/admin/routing"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(
        r.status() == 404 || r.status() == 405,
        "/admin/routing: {}",
        r.status()
    );
    let r = c
        .post(format!("{base}/admin/providers"))
        .json(&credential("p1", "sk-1"))
        .send()
        .await
        .unwrap();
    assert!(
        r.status() == 404 || r.status() == 405,
        "/admin/providers: {}",
        r.status()
    );
}

#[tokio::test]
async fn put_admin_config_still_works() {
    let base = start().await;
    let mut cfg = get_config(&base).await;
    cfg.credentials.push(credential("p9", "sk-9"));
    let r = reqwest::Client::new()
        .put(format!("{base}/admin/config"))
        .json(&cfg)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(get_config(&base).await.credentials.len(), 2);
}

#[tokio::test]
async fn error_envelope_matches_proxy_error_wire_body() {
    let base = start().await;
    let r = reqwest::Client::new()
        .delete(format!("{base}/admin/credentials/missing"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let env: proxy_admin_api::ErrorEnvelope = r.json().await.unwrap();
    assert_eq!(env.error.r#type, "bad_request");
    assert!(env.error.message.is_some_and(|m| !m.is_empty()));
}

#[tokio::test]
async fn credential_kinds_lists_every_kind_with_suggested_models() {
    let base = start().await;
    let r = reqwest::get(format!("{base}/admin/credential-kinds"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let body: proxy_admin_api::CredentialKindsResponse = r.json().await.unwrap();
    assert_eq!(body.kinds.len(), 9);
    let go = body.kinds.iter().find(|k| k.kind == "opencode_go").unwrap();
    let suggested: Vec<(&str, &str)> = go
        .suggested_models
        .iter()
        .map(|m| (m.name.as_str(), m.format.as_str()))
        .collect();
    assert_eq!(
        suggested,
        [
            ("minimax-*", "anthropic"),
            ("qwen3.*", "anthropic"),
            ("grok-4.5", "responses"),
            ("gpt-5.6-luna", "responses"),
        ]
    );
    assert!(
        body.kinds
            .iter()
            .filter(|k| k.kind != "opencode_go")
            .all(|k| k.suggested_models.is_empty())
    );
}
