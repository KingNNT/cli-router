//! Exact model entries ("aliases"): a client asks for a virtual model name and
//! the router serves it from the entry's `(credential, model)` targets.

use std::sync::Arc;

use bytes::Bytes;
use http::HeaderMap;
use proxy::adapters::providers::build_from_config;
use proxy::adapters::quota::InMemoryQuota;
use proxy::application::ports::{QuotaPort, UpstreamResponse};
use proxy::config::{
    AuthConfig, Config, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, RoutingStrategy, ThinkingLevel,
};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

fn anthropic_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "msg", "type": "message", "role": "assistant", "content": [],
        "model": "m", "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }))
}

fn openai_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "c", "object": "chat.completion", "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    }))
}

/// An upstream serving both formats, answering every request with `status`.
async fn upstream(status: u16) -> MockServer {
    let server = MockServer::start().await;
    let (anth, oai) = if status == 200 {
        (anthropic_ok(), openai_ok())
    } else {
        (
            ResponseTemplate::new(status).set_body_json(json!({"error": "nope"})),
            ResponseTemplate::new(status).set_body_json(json!({"error": "nope"})),
        )
    };
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(anth)
        .mount(&server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .respond_with(oai)
        .mount(&server)
        .await;
    server
}

fn credential(name: &str, server: &MockServer, mode: ProviderMode) -> CredentialConfig {
    CredentialConfig {
        name: name.into(),
        mode,
        kind: ProviderKind::Anthropic,
        auth: AuthConfig::Passthrough,
        anthropic_base_url: Some(server.uri()),
        openai_base_url: Some(format!("{}/v1", server.uri())),
        format_mode: FormatMode::Both,
        thinking_mode: proxy::config::ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    }
}

fn alias(name: &str, strategy: RoutingStrategy, targets: &[(&str, &str)]) -> ModelEntry {
    ModelEntry {
        name: name.into(),
        strategy,
        targets: targets
            .iter()
            .map(|(c, m)| ModelTarget {
                credential: (*c).into(),
                model: (*m).into(),
                thinking_level: ThinkingLevel::Unset,
                thinking_force: false,
                format: None,
            })
            .collect(),
    }
}

/// Wildcard entry `*` passing the requested model through to `credential`.
fn catch_all(credential: &str) -> ModelEntry {
    alias("*", RoutingStrategy::Failover, &[(credential, "*")])
}

/// `exact` entries are listed before the `wildcards`, as a user would.
fn config(
    credentials: Vec<CredentialConfig>,
    wildcards: Vec<ModelEntry>,
    exact: Vec<ModelEntry>,
) -> Config {
    let cfg = Config {
        port: 0,
        proxy_db: std::path::PathBuf::new(),
        pricing_db: std::path::PathBuf::new(),
        credentials,
        models: exact.into_iter().chain(wildcards).collect(),
        affinity: proxy::config::AffinityConfig {
            enabled: false,
            headers: vec![],
        },
        quota: vec![],
        router: Default::default(),
    };
    cfg.validate().expect("test config must be valid");
    cfg
}

async fn send(cfg: &Config, model: &str, openai: bool) -> UpstreamResponse {
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let router = build_from_config(cfg, reqwest::Client::new(), quota).unwrap();
    let body = Bytes::from(format!(
        r#"{{"model":"{model}","max_tokens":5,"messages":[]}}"#
    ));
    let res = if openai {
        router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
    } else {
        router
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await
    };
    res.unwrap_or_else(|e| panic!("forward failed: {e:?}"))
}

async fn models_received(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            v["model"].as_str().unwrap().to_string()
        })
        .collect()
}

fn status(resp: &UpstreamResponse) -> u16 {
    match resp {
        UpstreamResponse::Buffered { status, .. } | UpstreamResponse::Streaming { status, .. } => {
            *status
        }
    }
}

fn header<'a>(resp: &'a UpstreamResponse, name: &str) -> Option<&'a str> {
    let h = match resp {
        UpstreamResponse::Buffered { headers, .. }
        | UpstreamResponse::Streaming { headers, .. } => headers,
    };
    h.get(name).and_then(|v| v.to_str().ok())
}

#[tokio::test]
async fn alias_rewrites_model_for_target() {
    let zai = upstream(200).await;
    let cfg = config(
        vec![credential("zai", &zai, ProviderMode::Enabled)],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("zai", "glm-5")],
        )],
    );
    let resp = send(&cfg, "smart", false).await;
    assert_eq!(status(&resp), 200);
    assert_eq!(models_received(&zai).await, vec!["glm-5"]);
}

#[tokio::test]
async fn alias_response_headers_name_target() {
    let zai = upstream(200).await;
    let cfg = config(
        vec![credential("zai", &zai, ProviderMode::Enabled)],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("zai", "glm-5")],
        )],
    );
    let resp = send(&cfg, "smart", false).await;
    assert_eq!(header(&resp, "x-cli-router-provider"), Some("zai"));
    assert_eq!(header(&resp, "x-cli-router-model"), Some("glm-5"));
}

#[tokio::test]
async fn alias_fails_over_to_second_target_on_5xx() {
    let broken = upstream(503).await;
    let healthy = upstream(200).await;
    let cfg = config(
        vec![
            credential("broken", &broken, ProviderMode::Enabled),
            credential("healthy", &healthy, ProviderMode::Enabled),
        ],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("broken", "model-a"), ("healthy", "model-b")],
        )],
    );
    let resp = send(&cfg, "smart", false).await;
    assert_eq!(status(&resp), 200);
    assert_eq!(models_received(&broken).await, vec!["model-a"]);
    assert_eq!(models_received(&healthy).await, vec!["model-b"]);
    assert_eq!(header(&resp, "x-cli-router-model"), Some("model-b"));
}

#[tokio::test]
async fn alias_with_two_models_on_one_provider_fails_over_between_them() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::body_partial_json(json!({"model": "big"})))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::body_partial_json(json!({"model": "small"})))
        .respond_with(anthropic_ok())
        .mount(&server)
        .await;
    let cfg = config(
        vec![credential("one", &server, ProviderMode::Enabled)],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("one", "big"), ("one", "small")],
        )],
    );
    let resp = send(&cfg, "smart", false).await;
    assert_eq!(status(&resp), 200);
    assert_eq!(models_received(&server).await, vec!["big", "small"]);
}

#[tokio::test]
async fn alias_round_robin_cools_down_on_429() {
    let limited = upstream(429).await;
    let healthy = upstream(200).await;
    let cfg = config(
        vec![
            credential("limited", &limited, ProviderMode::Enabled),
            credential("healthy", &healthy, ProviderMode::Enabled),
        ],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::RoundRobin,
            &[("limited", "a"), ("healthy", "b")],
        )],
    );
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let router = build_from_config(&cfg, reqwest::Client::new(), quota).unwrap();
    for _ in 0..4 {
        let body = Bytes::from(r#"{"model":"smart","max_tokens":5,"messages":[]}"#);
        let resp = router
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await
            .unwrap();
        assert_eq!(status(&resp), 200);
    }
    assert_eq!(
        limited.received_requests().await.unwrap().len(),
        1,
        "a 429 cools the target down; later requests skip it"
    );
    assert_eq!(healthy.received_requests().await.unwrap().len(), 4);
}

#[tokio::test]
async fn exact_entry_beats_matching_wildcard_entry() {
    let rule_target = upstream(200).await;
    let alias_target = upstream(200).await;
    let cfg = config(
        vec![
            credential("rule", &rule_target, ProviderMode::Enabled),
            credential("alias", &alias_target, ProviderMode::Enabled),
        ],
        vec![catch_all("rule")],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("alias", "glm-5")],
        )],
    );
    send(&cfg, "smart", false).await;
    assert_eq!(models_received(&alias_target).await, vec!["glm-5"]);
    assert!(rule_target.received_requests().await.unwrap().is_empty());

    send(&cfg, "other", false).await;
    assert_eq!(models_received(&rule_target).await, vec!["other"]);
}

#[tokio::test]
async fn parked_exact_entry_falls_through_to_wildcard() {
    let parked = upstream(200).await;
    let rule_target = upstream(200).await;
    let cfg = config(
        vec![
            credential("parked", &parked, ProviderMode::Monitor),
            credential("rule", &rule_target, ProviderMode::Enabled),
        ],
        vec![catch_all("rule")],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("parked", "glm-5")],
        )],
    );
    send(&cfg, "smart", false).await;
    assert!(parked.received_requests().await.unwrap().is_empty());
    assert_eq!(models_received(&rule_target).await, vec!["smart"]);
}

#[tokio::test]
async fn alias_works_for_openai_client() {
    let zai = upstream(200).await;
    let cfg = config(
        vec![credential("zai", &zai, ProviderMode::Enabled)],
        vec![],
        vec![alias(
            "smart",
            RoutingStrategy::Failover,
            &[("zai", "glm-5")],
        )],
    );
    let resp = send(&cfg, "smart", true).await;
    assert_eq!(status(&resp), 200);
    let reqs = zai.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url.path(), "/v1/chat/completions");
    assert_eq!(models_received(&zai).await, vec!["glm-5"]);
}
