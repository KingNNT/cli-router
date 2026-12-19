//! `POST /v1/usage/ingest` (virtual key with `usage.ingest`) and
//! `GET /admin/collected-usage/summary` (session with `usage.read`).

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::NaiveDate;
use hub::adapters::auth::RandomTokens;
use hub::adapters::pricing::PricingSnapshot;
use hub::adapters::storage::memory_auth::InMemoryAuthRepository;
use hub::adapters::storage::memory_collected_usage::InMemoryCollectedUsage;
use hub::application::ProxyError;
use hub::application::auth::{
    AuthService, Authenticator, CreateApiKey, ManageUsers, NewKey, NewUser, PasswordHasher,
};
use hub::application::use_cases::CollectedUsage;
use hub::frameworks::collected::build_collected_router;
use serde_json::{Value, json};
use shared::adapters::clock::SystemClock;
use shared::domain::entities::ModelPricing;
use shared::domain::value_objects::{ModelId, PricePerToken};
use tower::ServiceExt;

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
    app: Router,
    /// alice's key with `usage.ingest`
    ingest_key: String,
    /// alice's key with only `llm.invoke:*`
    invoke_key: String,
    /// bob's key with `usage.ingest`
    bob_key: String,
    /// alice (admin) session token
    alice: String,
    /// bob (only usage.read) session token
    bob: String,
}

async fn setup() -> Setup {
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
    for (name, roles, perms) in [
        ("alice", vec!["admin".to_string()], vec![]),
        (
            "bob",
            vec![],
            vec!["usage.read".to_string(), "usage.ingest".to_string()],
        ),
    ] {
        users
            .create(NewUser {
                username: name.into(),
                password: "correct horse".into(),
                roles,
                permissions: perms,
            })
            .await
            .unwrap();
    }
    let (alice, alice_p) = service.login("alice", "correct horse").await.unwrap();
    let (bob, bob_p) = service.login("bob", "correct horse").await.unwrap();
    let create = CreateApiKey::new(
        service.clone(),
        repo.clone(),
        repo.clone(),
        Arc::new(RandomTokens),
        clock,
    );
    let key = |perm: &str| NewKey {
        name: perm.into(),
        expires_at_ms: None,
        roles: vec![],
        permissions: vec![perm.into()],
    };
    let ingest_key = create
        .execute(&alice_p, key("usage.ingest"))
        .await
        .unwrap()
        .0;
    let invoke_key = create
        .execute(&alice_p, key("llm.invoke:*"))
        .await
        .unwrap()
        .0;
    let bob_key = create.execute(&bob_p, key("usage.ingest")).await.unwrap().0;

    let opus = ModelPricing {
        lookup_key: "claude-opus-4-5".into(),
        model: ModelId::new("claude-opus-4-5").unwrap(),
        provider_id: "anthropic".into(),
        input_rate: PricePerToken::new(0.001).unwrap(),
        output_rate: PricePerToken::new(0.002).unwrap(),
        cache_read_rate: None,
        cache_write_rate: None,
        last_synced: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
    };
    let svc = Arc::new(CollectedUsage::new(
        Arc::new(InMemoryCollectedUsage::default()),
        Arc::new(PricingSnapshot::new(vec![opus])),
    ));
    let authenticator: Arc<dyn Authenticator> = service;
    Setup {
        app: build_collected_router(svc, authenticator),
        ingest_key,
        invoke_key,
        bob_key,
        alice,
        bob,
    }
}

fn row(id: &str, source: &str, model: &str) -> Value {
    json!({
        "source": source, "source_message_id": id, "session_id": "s1",
        "project": "/p", "model": model, "provider": "anthropic",
        "occurred_at_ms": 1_764_583_200_000_i64,
        "input_tokens": 100, "output_tokens": 10, "reasoning_tokens": 5,
        "cache_read_tokens": 0, "cache_write_tokens": 0,
        "source_cost_usd": null
    })
}

async fn ingest(s: &Setup, key: &str, rows: Vec<Value>) -> (StatusCode, Value) {
    let body = json!({"machine_name": "laptop", "rows": rows});
    let req = Request::post("/v1/usage/ingest")
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    send(s, req).await
}

async fn summary(s: &Setup, bearer: &str) -> (StatusCode, Value) {
    let req = Request::get("/admin/collected-usage/summary?from_ms=0&to_ms=9999999999999")
        .header("authorization", format!("Bearer {bearer}"))
        .body(Body::empty())
        .unwrap();
    send(s, req).await
}

async fn send(s: &Setup, req: Request<Body>) -> (StatusCode, Value) {
    let resp = s.app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn messages(summary: &Value) -> u64 {
    summary["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["messages"].as_u64().unwrap())
        .sum()
}

#[tokio::test]
async fn ingest_stores_priced_rows() {
    let s = setup().await;
    let (status, body) = ingest(
        &s,
        &s.ingest_key,
        vec![row("m1", "claude_code", "claude-opus-4-5")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accepted"], 1);
    let (_, sum) = summary(&s, &s.alice).await;
    // 100 in × 0.001 + (10 out + 5 reasoning) × 0.002
    let cost = sum["models"][0]["cost_usd"].as_f64().unwrap();
    assert!((cost - 0.13).abs() < 1e-9, "{sum}");
    assert_eq!(sum["machines"][0]["key"], "laptop/claude_code");
}

#[tokio::test]
async fn ingest_needs_usage_ingest() {
    let s = setup().await;
    let (status, _) = ingest(&s, &s.invoke_key, vec![row("m1", "codex", "gpt-5")]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = ingest(&s, "sk-hub-nope", vec![row("m1", "codex", "gpt-5")]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, sum) = summary(&s, &s.alice).await;
    assert_eq!(messages(&sum), 0);
}

#[tokio::test]
async fn ingest_rejects_a_bad_batch_whole() {
    let s = setup().await;
    for rows in [
        vec![row("ok", "codex", "gpt-5"), row("bad", "cursor", "gpt-5")],
        vec![row("", "codex", "gpt-5")],
        (0..1001)
            .map(|i| row(&i.to_string(), "codex", "gpt-5"))
            .collect(),
    ] {
        let (status, _) = ingest(&s, &s.ingest_key, rows).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (_, sum) = summary(&s, &s.alice).await;
    assert_eq!(messages(&sum), 0);
}

#[tokio::test]
async fn summary_shows_only_my_rows_without_read_all() {
    let s = setup().await;
    ingest(&s, &s.ingest_key, vec![row("a", "codex", "gpt-5")]).await;
    ingest(&s, &s.bob_key, vec![row("b", "opencode", "glm-4.6")]).await;
    let (status, bob) = summary(&s, &s.bob).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(messages(&bob), 1);
    assert_eq!(bob["models"][0]["key"], "glm-4.6");
    let (_, alice) = summary(&s, &s.alice).await;
    assert_eq!(messages(&alice), 2);
}

#[tokio::test]
async fn summary_needs_a_session_not_a_key() {
    let s = setup().await;
    let (status, _) = summary(&s, &s.ingest_key).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
