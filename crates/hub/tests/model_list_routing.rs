//! Model-list routing: exact name → `credential/model` namespace → wildcard
//! names in list order, with thinking and wire format chosen per target.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::HeaderMap;
use hub::adapters::providers::build_from_model_list;
use hub::adapters::quota::InMemoryQuota;
use hub::application::errors::ProxyError;
use hub::application::ports::{Provider, QuotaPort, UpstreamResponse};
use hub::config::{
    AuthConfig, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind, ProviderMode,
    RoutingStrategy, ThinkingLevel, ThinkingMode, WireFormat,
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

fn responses_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "resp_1",
        "model": "m",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "hello"}]
        }],
        "usage": {"input_tokens": 3, "output_tokens": 2}
    }))
}

/// An upstream serving all three endpoints, answering every request with 200.
async fn upstream() -> MockServer {
    let server = MockServer::start().await;
    for (path, template) in [
        ("/v1/messages", anthropic_ok()),
        ("/v1/chat/completions", openai_ok()),
        ("/v1/responses", responses_ok()),
    ] {
        Mock::given(matchers::method("POST"))
            .and(matchers::path(path))
            .respond_with(template)
            .mount(&server)
            .await;
    }
    server
}

/// A credential whose Anthropic base is the server root and whose OpenAI base
/// is `{server}/v1`, so each wire format has a distinct, assertable path.
fn credential(name: &str, server: &MockServer, mode: ProviderMode) -> CredentialConfig {
    CredentialConfig {
        name: name.into(),
        mode,
        kind: ProviderKind::Anthropic,
        auth: AuthConfig::ApiKey {
            value: "test-key".into(),
        },
        anthropic_base_url: Some(server.uri()),
        openai_base_url: Some(format!("{}/v1", server.uri())),
        format_mode: FormatMode::Both,
        thinking_mode: ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    }
}

fn target(credential: &str, model: &str) -> ModelTarget {
    ModelTarget {
        credential: credential.into(),
        model: model.into(),
        thinking_level: ThinkingLevel::Unset,
        thinking_force: false,
        format: None,
    }
}

fn entry(name: &str, targets: Vec<ModelTarget>) -> ModelEntry {
    ModelEntry {
        name: name.into(),
        strategy: RoutingStrategy::Failover,
        targets,
    }
}

fn router(credentials: &[CredentialConfig], models: &[ModelEntry]) -> Arc<dyn Provider> {
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    build_from_model_list(
        credentials,
        models,
        &Default::default(),
        Default::default(),
        reqwest::Client::new(),
        quota,
    )
    .unwrap()
}

fn body_for(model: &str) -> Bytes {
    Bytes::from(format!(
        r#"{{"model":"{model}","max_tokens":5,"messages":[]}}"#
    ))
}

async fn anthropic_request(
    router: &dyn Provider,
    model: &str,
) -> Result<UpstreamResponse, ProxyError> {
    router
        .forward("/v1/messages", &HeaderMap::new(), body_for(model), false)
        .await
}

async fn openai_request(
    router: &dyn Provider,
    model: &str,
) -> Result<UpstreamResponse, ProxyError> {
    router
        .forward_openai(
            "/chat/completions",
            &HeaderMap::new(),
            body_for(model),
            false,
        )
        .await
}

/// `(path, body)` of every request the upstream received.
async fn received(server: &MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            (
                r.url.path().to_string(),
                serde_json::from_slice(&r.body).unwrap(),
            )
        })
        .collect()
}

async fn paths(server: &MockServer) -> Vec<String> {
    received(server).await.into_iter().map(|(p, _)| p).collect()
}

fn header<'a>(resp: &'a UpstreamResponse, name: &str) -> Option<&'a str> {
    let h = match resp {
        UpstreamResponse::Buffered { headers, .. }
        | UpstreamResponse::Streaming { headers, .. } => headers,
    };
    h.get(name).and_then(|v| v.to_str().ok())
}

// (a) exact name beats a matching wildcard.
#[tokio::test]
async fn exact_name_beats_a_matching_wildcard() {
    let wild = upstream().await;
    let exact = upstream().await;
    let router = router(
        &[
            credential("wild", &wild, ProviderMode::Enabled),
            credential("exact", &exact, ProviderMode::Enabled),
        ],
        // The wildcard is listed first: list order must not beat an exact match.
        &[
            entry("claude-*", vec![target("wild", "*")]),
            entry("claude-3", vec![target("exact", "*")]),
        ],
    );

    anthropic_request(router.as_ref(), "claude-3")
        .await
        .unwrap();

    assert_eq!(received(&exact).await.len(), 1);
    assert_eq!(received(&wild).await.len(), 0);
}

#[tokio::test]
async fn exact_model_rewrites_the_upstream_model_and_names_the_target() {
    let server = upstream().await;
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("smart", vec![target("acct", "glm-5")])],
    );

    let resp = anthropic_request(router.as_ref(), "smart").await.unwrap();

    assert_eq!(received(&server).await[0].1["model"], "glm-5");
    assert_eq!(header(&resp, "x-cli-router-provider"), Some("acct"));
    assert_eq!(header(&resp, "x-cli-router-model"), Some("glm-5"));
}

// (b) `credential/model` namespace.
#[tokio::test]
async fn namespace_reaches_an_enabled_credential_with_the_bare_model() {
    let server = upstream().await;
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("other", vec![target("acct", "x")])],
    );

    let resp = anthropic_request(router.as_ref(), "acct/glm-5")
        .await
        .unwrap();

    assert_eq!(received(&server).await[0].1["model"], "glm-5");
    assert_eq!(header(&resp, "x-cli-router-provider"), Some("acct"));
}

#[tokio::test]
async fn namespace_does_not_resolve_for_a_monitor_credential() {
    let parked = upstream().await;
    let live = upstream().await;
    let router = router(
        &[
            credential("parked", &parked, ProviderMode::Monitor),
            credential("live", &live, ProviderMode::Enabled),
        ],
        &[entry("*", vec![target("live", "*")])],
    );

    let err = anthropic_request(router.as_ref(), "parked/claude-3")
        .await
        .err()
        .expect("a parked credential must not serve a namespaced request");

    assert!(err.to_string().contains("parked"), "got: {err}");
    assert_eq!(received(&parked).await.len(), 0);
}

// A wildcard naming a prefix that is not a credential still serves it.
#[tokio::test]
async fn slash_wildcard_serves_a_prefix_that_is_not_a_credential() {
    let live = upstream().await;
    let router = router(
        &[credential("live", &live, ProviderMode::Enabled)],
        &[entry("openrouter/*", vec![target("live", "*")])],
    );

    anthropic_request(router.as_ref(), "openrouter/claude-3")
        .await
        .unwrap();

    let got = received(&live).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["model"], "openrouter/claude-3");
}

// An exact model name containing `/` wins over namespace resolution.
#[tokio::test]
async fn exact_name_with_a_slash_beats_namespace_resolution() {
    let ns = upstream().await;
    let model = upstream().await;
    let router = router(
        &[
            credential("acct", &ns, ProviderMode::Enabled),
            credential("other", &model, ProviderMode::Enabled),
        ],
        &[entry("acct/special", vec![target("other", "m")])],
    );

    anthropic_request(router.as_ref(), "acct/special")
        .await
        .unwrap();

    assert_eq!(received(&model).await.len(), 1);
    assert_eq!(received(&ns).await.len(), 0);
}

// (c) a wildcard with `model: "*"` sends the client's model name upstream.
#[tokio::test]
async fn wildcard_with_star_target_forwards_the_clients_model_name() {
    let server = upstream().await;
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("minimax-*", vec![target("acct", "*")])],
    );

    let resp = anthropic_request(router.as_ref(), "minimax-m2")
        .await
        .unwrap();

    assert_eq!(received(&server).await[0].1["model"], "minimax-m2");
    assert_eq!(header(&resp, "x-cli-router-model"), Some("minimax-m2"));
}

#[tokio::test]
async fn wildcards_match_in_list_order() {
    let first = upstream().await;
    let second = upstream().await;
    let router = router(
        &[
            credential("first", &first, ProviderMode::Enabled),
            credential("second", &second, ProviderMode::Enabled),
        ],
        &[
            entry("gpt-*", vec![target("first", "*")]),
            entry("*", vec![target("second", "*")]),
        ],
    );

    anthropic_request(router.as_ref(), "gpt-5").await.unwrap();
    anthropic_request(router.as_ref(), "claude-3")
        .await
        .unwrap();

    assert_eq!(received(&first).await.len(), 1);
    assert_eq!(received(&second).await.len(), 1);
}

// (d) thinking is chosen per target, not per credential.
fn openai_credential(name: &str, server: &MockServer) -> CredentialConfig {
    CredentialConfig {
        kind: ProviderKind::OpenAi,
        anthropic_base_url: None,
        ..credential(name, server, ProviderMode::Enabled)
    }
}

#[tokio::test]
async fn thinking_is_injected_for_the_target_that_asks_for_it_only() {
    let server = upstream().await;
    let mut high = target("oai", "gpt-5");
    high.thinking_level = ThinkingLevel::High;
    high.thinking_force = true;
    let router = router(
        &[openai_credential("oai", &server)],
        &[
            entry("deep", vec![high]),
            entry("plain", vec![target("oai", "gpt-5")]),
        ],
    );

    openai_request(router.as_ref(), "deep").await.unwrap();
    openai_request(router.as_ref(), "plain").await.unwrap();

    let got = received(&server).await;
    assert_eq!(got[0].1["reasoning_effort"], "high");
    assert!(
        got[1].1.get("reasoning_effort").is_none(),
        "a target without a thinking level must not inherit another target's: {}",
        got[1].1
    );
}

// (e) a target's format forces the wire format.
#[tokio::test]
async fn format_anthropic_sends_an_openai_client_to_the_messages_endpoint() {
    let server = upstream().await;
    let mut anthropic = target("acct", "*");
    anthropic.format = Some(WireFormat::Anthropic);
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[
            entry("claude-*", vec![anthropic]),
            entry("gpt-*", vec![target("acct", "*")]),
        ],
    );

    openai_request(router.as_ref(), "claude-3").await.unwrap();
    openai_request(router.as_ref(), "gpt-5").await.unwrap();

    assert_eq!(
        paths(&server).await,
        vec!["/v1/messages", "/v1/chat/completions"],
        "only the target with format=anthropic leaves the OpenAI wire"
    );
}

#[tokio::test]
async fn format_openai_sends_an_anthropic_client_to_chat_completions() {
    let server = upstream().await;
    let mut chat = target("acct", "*");
    chat.format = Some(WireFormat::OpenAi);
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("*", vec![chat])],
    );

    anthropic_request(router.as_ref(), "claude-3")
        .await
        .unwrap();

    assert_eq!(paths(&server).await, vec!["/v1/chat/completions"]);
}

#[tokio::test]
async fn format_responses_sends_the_request_to_the_responses_endpoint() {
    let server = upstream().await;
    let mut responses = target("acct", "*");
    responses.format = Some(WireFormat::Responses);
    let router = router(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("grok-*", vec![responses])],
    );

    let resp = openai_request(router.as_ref(), "grok-4.5").await.unwrap();

    assert_eq!(paths(&server).await, vec!["/v1/responses"]);
    let UpstreamResponse::Buffered { body, .. } = resp else {
        panic!("expected a buffered response");
    };
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "hello");
}

// A format the credential has no endpoint for is ignored, not black-holed.
#[tokio::test]
async fn forced_format_without_an_endpoint_falls_back_to_the_credentials_urls() {
    let server = upstream().await;
    let mut anthropic = target("oai", "gpt-5");
    anthropic.format = Some(WireFormat::Anthropic);
    let router = router(
        &[openai_credential("oai", &server)],
        &[entry("gpt-5", vec![anthropic])],
    );

    openai_request(router.as_ref(), "gpt-5").await.unwrap();

    assert_eq!(paths(&server).await, vec!["/v1/chat/completions"]);
}

// Namespace inheritance: `credential/model` uses the settings of the first
// model entry that serves that model on that credential.
#[tokio::test]
async fn namespace_inherits_format_from_the_matching_model_entry() {
    let server = upstream().await;
    let mut anthropic = target("og", "*");
    anthropic.format = Some(WireFormat::Anthropic);
    let router = router(
        &[credential("og", &server, ProviderMode::Enabled)],
        &[entry("minimax-*", vec![anthropic])],
    );

    openai_request(router.as_ref(), "og/minimax-m2")
        .await
        .unwrap();
    openai_request(router.as_ref(), "og/glm-5").await.unwrap();

    let got = received(&server).await;
    assert_eq!(got[0].0, "/v1/messages", "minimax-* is Anthropic on og");
    assert_eq!(got[0].1["model"], "minimax-m2", "bare name goes upstream");
    assert_eq!(
        got[1].0, "/v1/chat/completions",
        "no entry matches glm-5, so defaults apply"
    );
}

#[tokio::test]
async fn namespace_inherits_thinking_from_the_matching_model_entry() {
    let server = upstream().await;
    let mut high = target("oai", "*");
    high.thinking_level = ThinkingLevel::High;
    high.thinking_force = true;
    let router = router(
        &[openai_credential("oai", &server)],
        &[entry("gpt-*", vec![high])],
    );

    openai_request(router.as_ref(), "oai/gpt-5").await.unwrap();
    openai_request(router.as_ref(), "oai/o3").await.unwrap();

    let got = received(&server).await;
    assert_eq!(got[0].1["reasoning_effort"], "high");
    assert!(got[1].1.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn namespace_inherits_from_the_first_matching_entry_on_that_credential() {
    let server = upstream().await;
    let other = upstream().await;
    let mut anthropic = target("og", "*");
    anthropic.format = Some(WireFormat::Anthropic);
    let mut openai = target("og", "*");
    openai.format = Some(WireFormat::OpenAi);
    let router = router(
        &[
            credential("og", &server, ProviderMode::Enabled),
            credential("other", &other, ProviderMode::Enabled),
        ],
        &[
            // An entry on a different credential never donates settings.
            entry("minimax-*", vec![target("other", "*")]),
            entry("minimax-m2", vec![anthropic]),
            entry("minimax-*", vec![openai]),
        ],
    );

    anthropic_request(router.as_ref(), "og/minimax-m2")
        .await
        .unwrap();

    assert_eq!(paths(&server).await, vec!["/v1/messages"]);
}

// (f) a model whose targets are all monitor falls through to the next match.
#[tokio::test]
async fn model_with_only_monitor_targets_falls_through_to_the_next_wildcard() {
    let parked = upstream().await;
    let live = upstream().await;
    let router = router(
        &[
            credential("parked", &parked, ProviderMode::Monitor),
            credential("live", &live, ProviderMode::Enabled),
        ],
        &[
            entry("claude-*", vec![target("parked", "*")]),
            entry("*", vec![target("live", "*")]),
        ],
    );

    anthropic_request(router.as_ref(), "claude-3")
        .await
        .unwrap();

    assert_eq!(received(&live).await.len(), 1);
    assert_eq!(received(&parked).await.len(), 0);
}

#[tokio::test]
async fn exact_model_with_only_monitor_targets_falls_through_to_wildcards() {
    let parked = upstream().await;
    let live = upstream().await;
    let router = router(
        &[
            credential("parked", &parked, ProviderMode::Monitor),
            credential("live", &live, ProviderMode::Enabled),
        ],
        &[
            entry("smart", vec![target("parked", "glm-5")]),
            entry("*", vec![target("live", "*")]),
        ],
    );

    anthropic_request(router.as_ref(), "smart").await.unwrap();

    assert_eq!(received(&live).await.len(), 1);
    assert_eq!(received(&live).await[0].1["model"], "smart");
    assert_eq!(received(&parked).await.len(), 0);
}

#[tokio::test]
async fn monitor_target_is_dropped_and_the_next_target_serves() {
    let parked = upstream().await;
    let live = upstream().await;
    let router = router(
        &[
            credential("parked", &parked, ProviderMode::Monitor),
            credential("live", &live, ProviderMode::Enabled),
        ],
        &[entry(
            "smart",
            vec![target("parked", "a"), target("live", "b")],
        )],
    );

    anthropic_request(router.as_ref(), "smart").await.unwrap();

    assert_eq!(received(&live).await[0].1["model"], "b");
    assert_eq!(received(&parked).await.len(), 0);
}

#[tokio::test]
async fn namespace_inheritance_ignores_a_monitor_credentials_entries() {
    let parked = upstream().await;
    let live = upstream().await;
    let mut anthropic = target("parked", "*");
    anthropic.format = Some(WireFormat::Anthropic);
    let router = router(
        &[
            credential("parked", &parked, ProviderMode::Monitor),
            credential("live", &live, ProviderMode::Enabled),
        ],
        &[entry("minimax-*", vec![anthropic])],
    );

    // `live` has no entry for minimax-m2, so it gets defaults (OpenAI wire).
    openai_request(router.as_ref(), "live/minimax-m2")
        .await
        .unwrap();

    assert_eq!(paths(&live).await, vec!["/v1/chat/completions"]);
}

// (g) credentials cap concurrency across every model that targets them.
#[tokio::test]
async fn two_models_on_one_credential_share_its_concurrency_cap() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(anthropic_ok().set_delay(Duration::from_millis(400)))
        .mount(&server)
        .await;
    let mut acct = credential("acct", &server, ProviderMode::Enabled);
    acct.max_concurrent = Some(1);
    let router = router(
        &[acct],
        &[
            entry("one", vec![target("acct", "m1")]),
            entry("two", vec![target("acct", "m2")]),
        ],
    );

    let slow = {
        let router = router.clone();
        tokio::spawn(async move { anthropic_request(router.as_ref(), "one").await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = anthropic_request(router.as_ref(), "two").await;

    assert!(
        matches!(second, Err(ProxyError::UpstreamRateLimited { .. })),
        "the second model must hit the credential's single permit"
    );
    slow.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_target_naming_a_disabled_credential_fails_the_build() {
    let server = upstream().await;
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let result = build_from_model_list(
        &[credential("off", &server, ProviderMode::Disabled)],
        &[entry("smart", vec![target("off", "m")])],
        &Default::default(),
        Default::default(),
        reqwest::Client::new(),
        quota,
    );
    let err = result.err().expect("a disabled credential must not build");
    assert!(err.to_string().contains("off"), "got: {err}");
}

#[tokio::test]
async fn a_target_naming_an_unknown_credential_fails_the_build() {
    let server = upstream().await;
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let result = build_from_model_list(
        &[credential("acct", &server, ProviderMode::Enabled)],
        &[entry("smart", vec![target("typo", "m")])],
        &Default::default(),
        Default::default(),
        reqwest::Client::new(),
        quota,
    );
    let err = result.err().expect("an unknown credential must not build");
    assert!(err.to_string().contains("typo"), "got: {err}");
}

// Codex only speaks the Responses API; a target forced to `responses` on a
// codex-kind credential must still reach the upstream.
#[tokio::test]
async fn codex_credential_with_format_responses_reaches_the_upstream() {
    let server = MockServer::start().await;
    let sse_body = [
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello from Codex!\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"model\":\"gpt-5.4\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n",
    ]
    .join("");
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/responses"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&server)
        .await;
    let codex = CredentialConfig {
        kind: ProviderKind::Codex,
        auth: AuthConfig::Bearer {
            value: "token".into(),
        },
        anthropic_base_url: None,
        openai_base_url: Some(server.uri()),
        ..credential("cx", &server, ProviderMode::Enabled)
    };
    let mut responses = target("cx", "*");
    responses.format = Some(WireFormat::Responses);
    let router = router(&[codex], &[entry("gpt-*", vec![responses])]);

    let resp = openai_request(router.as_ref(), "gpt-5.4").await.unwrap();

    let UpstreamResponse::Buffered { status, body, .. } = resp else {
        panic!("expected a buffered response");
    };
    assert_eq!(status, 200);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Hello from Codex!");
    assert_eq!(paths(&server).await, vec!["/responses"]);
}
