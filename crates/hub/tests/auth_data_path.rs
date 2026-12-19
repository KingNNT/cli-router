//! `/v1/*` needs a virtual key, checked against `llm.invoke:<glob>`.

mod common;

use std::sync::Arc;

use hub::adapters::auth::RandomTokens;
use hub::adapters::storage::memory_auth::InMemoryAuthRepository;
use hub::application::ProxyError;
use hub::application::auth::{
    AuthService, Authenticator, CreateApiKey, ManageUsers, NewKey, NewUser, PasswordHasher,
};
use hub::config::AuthConfig;
use serde_json::{Value, json};
use shared::adapters::clock::SystemClock;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

struct PlainHasher;

impl PasswordHasher for PlainHasher {
    fn hash(&self, password: &str) -> Result<String, ProxyError> {
        Ok(format!("plain:{password}"))
    }
    fn verify(&self, password: &str, hash: &str) -> bool {
        hash == format!("plain:{password}")
    }
}

struct Setup {
    proxy: common::Proxy,
    upstream: MockServer,
    /// key → `llm.invoke:*`
    all: String,
    /// key → `llm.invoke:glm-*`
    glm: String,
}

fn anthropic_ok() -> Value {
    json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "text", "text": "hi"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 3, "output_tokens": 1}
    })
}

fn openai_ok() -> Value {
    json!({
        "id": "c1", "object": "chat.completion", "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
    })
}

async fn setup() -> Setup {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(anthropic_ok()))
        .mount(&upstream)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_ok()))
        .mount(&upstream)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"input_tokens": 7})))
        .mount(&upstream)
        .await;

    let mut cred = common::credential("zai", &upstream.uri());
    cred.auth = AuthConfig::ApiKey {
        value: "secret".into(),
    };
    let cfg = common::config(
        vec![cred],
        vec![
            common::passthrough("glm-*", "zai"),
            common::passthrough("*", "zai"),
        ],
    );

    let repo = Arc::new(InMemoryAuthRepository::new());
    let clock = Arc::new(SystemClock);
    let service = Arc::new(AuthService::new(
        repo.clone(),
        repo.clone(),
        Arc::new(PlainHasher),
        Arc::new(RandomTokens),
        clock.clone(),
    ));
    let users = ManageUsers::new(
        service.clone(),
        repo.clone(),
        repo.clone(),
        Arc::new(PlainHasher),
    );
    users
        .create(NewUser {
            username: "alice".into(),
            password: "correct horse".into(),
            roles: vec!["admin".into()],
            permissions: vec![],
        })
        .await
        .unwrap();
    let (_, owner) = service.login("alice", "correct horse").await.unwrap();
    let create = CreateApiKey::new(
        service.clone(),
        repo.clone(),
        repo.clone(),
        Arc::new(RandomTokens),
        clock,
    );
    let key = |glob: &str| NewKey {
        name: glob.into(),
        expires_at_ms: None,
        roles: vec![],
        permissions: vec![format!("llm.invoke:{glob}")],
    };
    let all = create.execute(&owner, key("*")).await.unwrap().0;
    let glm = create.execute(&owner, key("glm-*")).await.unwrap().0;
    let authenticator: Arc<dyn Authenticator> = service;
    let proxy = common::start_with_auth(cfg, authenticator).await;
    Setup {
        proxy,
        upstream,
        all,
        glm,
    }
}

async fn post(s: &Setup, route: &str, key: Option<&str>, body: Value) -> reqwest::Response {
    let mut req = reqwest::Client::new()
        .post(format!("{}{route}", s.proxy))
        .json(&body);
    if let Some(k) = key {
        req = req.header("x-api-key", k);
    }
    req.send().await.unwrap()
}

fn messages(model: &str) -> Value {
    json!({"model": model, "max_tokens": 5, "messages": [{"role": "user", "content": "hi"}]})
}

fn chat(model: &str) -> Value {
    json!({"model": model, "messages": [{"role": "user", "content": "hi"}]})
}

async fn upstream_calls(s: &Setup) -> Vec<Request> {
    s.upstream.received_requests().await.unwrap_or_default()
}

#[tokio::test]
async fn missing_key_is_401() {
    let s = setup().await;
    let r = post(&s, "/v1/messages", None, messages("glm-4.7")).await;
    assert_eq!(r.status(), 401);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["type"], "authentication_error");
    let r = reqwest::get(format!("{}/v1/models", s.proxy))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(upstream_calls(&s).await.is_empty());
}

#[tokio::test]
async fn unknown_key_is_401() {
    let s = setup().await;
    for key in ["sk-hub-nope", "sk-ant-api03-provider-key"] {
        let r = post(&s, "/v1/messages", Some(key), messages("glm-4.7")).await;
        assert_eq!(r.status(), 401, "{key}");
    }
    let r = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", s.proxy))
        .bearer_auth("sk-hub-nope")
        .json(&chat("glm-4.7"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn bearer_key_is_accepted() {
    let s = setup().await;
    let r = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", s.proxy))
        .bearer_auth(&s.all)
        .json(&chat("glm-4.7"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
}

#[tokio::test]
async fn key_without_model_permission_is_403_and_not_routed() {
    let s = setup().await;
    let r = post(
        &s,
        "/v1/messages",
        Some(&s.glm),
        messages("claude-sonnet-4"),
    )
    .await;
    assert_eq!(r.status(), 403);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["type"], "permission_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("claude-sonnet-4")
    );
    assert!(upstream_calls(&s).await.is_empty());
    let r = post(&s, "/v1/messages", Some(&s.glm), messages("glm-4.7")).await;
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn namespaced_model_needs_its_own_glob() {
    let s = setup().await;
    let r = post(&s, "/v1/messages", Some(&s.glm), messages("zai/glm-4.7")).await;
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn count_tokens_and_responses_check_the_model() {
    let s = setup().await;
    let r = post(
        &s,
        "/v1/messages/count_tokens",
        Some(&s.glm),
        messages("claude-x"),
    )
    .await;
    assert_eq!(r.status(), 403);
    let r = post(
        &s,
        "/v1/responses",
        Some(&s.glm),
        json!({"model": "claude-x", "input": "hi"}),
    )
    .await;
    assert_eq!(r.status(), 403);
    assert!(upstream_calls(&s).await.is_empty());
    let r = post(
        &s,
        "/v1/messages/count_tokens",
        Some(&s.glm),
        messages("glm-4.7"),
    )
    .await;
    assert_eq!(r.status(), 200);
    let r = post(
        &s,
        "/v1/responses",
        Some(&s.glm),
        json!({"model": "glm-4.7", "input": "hi"}),
    )
    .await;
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn virtual_key_is_not_forwarded_upstream() {
    let s = setup().await;
    let r = post(&s, "/v1/messages", Some(&s.all), messages("glm-4.7")).await;
    assert_eq!(r.status(), 200);
    let r = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", s.proxy))
        .bearer_auth(&s.all)
        .json(&chat("glm-4.7"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let calls = upstream_calls(&s).await;
    assert_eq!(calls.len(), 2);
    for call in calls {
        for (name, value) in call.headers.iter() {
            let v = value.to_str().unwrap_or_default();
            assert!(!v.contains("sk-hub-"), "{name}: {v}");
        }
        let sent = call
            .headers
            .get("x-api-key")
            .map(|v| v.to_str().unwrap().to_string())
            .or_else(|| {
                call.headers
                    .get("authorization")
                    .map(|v| v.to_str().unwrap().to_string())
            });
        assert!(
            matches!(sent.as_deref(), Some("secret") | Some("Bearer secret")),
            "{sent:?}"
        );
    }
}

#[tokio::test]
async fn models_list_is_filtered() {
    let s = setup().await;
    let list = |key: String| {
        let base = s.proxy.base.clone();
        async move {
            let body: Value = reqwest::Client::new()
                .get(format!("{base}/v1/models"))
                .header("x-api-key", key)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(list(s.all.clone()).await, ["glm-*", "*"]);
    assert_eq!(list(s.glm.clone()).await, ["glm-*"]);
}

#[tokio::test]
async fn request_log_records_user_and_key() {
    let s = setup().await;
    let r = post(&s, "/v1/messages", Some(&s.glm), messages("glm-4.7")).await;
    assert_eq!(r.status(), 200);
    let rows = s
        .proxy
        .read
        .recent(10, 0, &Default::default())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].user_id.is_some());
    assert!(rows[0].api_key_id.is_some());
}
