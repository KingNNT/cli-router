//! `POST /v1/responses` — served by translating to Chat Completions and back,
//! against OpenAI-only and Anthropic-only upstreams.

mod common;

use hub::config::{CredentialConfig, FormatMode};
use serde_json::{Value, json};
use std::time::Duration;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

fn openai_only(name: &str, server: &MockServer) -> CredentialConfig {
    let mut p = common::credential(name, &server.uri());
    p.anthropic_base_url = None;
    p.format_mode = FormatMode::OpenAi;
    p
}

fn anthropic_only(name: &str, server: &MockServer) -> CredentialConfig {
    let mut p = common::credential(name, &server.uri());
    p.openai_base_url = None;
    p.format_mode = FormatMode::Anthropic;
    p
}

async fn proxy_for(provider: CredentialConfig) -> common::Proxy {
    let name = provider.name.clone();
    common::start_with_config(common::config(
        vec![provider],
        vec![common::passthrough("*", &name)],
    ))
    .await
}

async fn post(base: &common::Proxy, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}/v1/responses"))
        .json(&body)
        .send()
        .await
        .unwrap()
}

/// The request log row for the only request, once it has finished.
async fn logged_row(proxy: &common::Proxy) -> hub::domain::RequestRow {
    for _ in 0..50 {
        let rows = proxy.read.recent(10, 0, &Default::default()).await.unwrap();
        if let Some(r) = rows.first().filter(|r| r.status != "started") {
            return r.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("request was never finished in the log");
}

#[tokio::test]
async fn buffered_request_against_openai_upstream() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .and(matchers::body_partial_json(json!({
            "model": "glm-5",
            "messages": [{"role": "system", "content": "be brief"},
                         {"role": "user", "content": "hi"}],
            "max_tokens": 20
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "glm-5",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "hello"}}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let proxy = proxy_for(openai_only("oai", &server)).await;

    let r = post(
        &proxy,
        json!({"model": "glm-5", "instructions": "be brief", "input": "hi",
               "max_output_tokens": 20}),
    )
    .await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["object"], "response");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output_text"], "hello");
    assert_eq!(body["usage"]["input_tokens"], 5);

    let row = logged_row(&proxy).await;
    assert_eq!(row.status, "completed");
    assert_eq!(row.provider, "oai");
    assert_eq!(row.input_tokens, Some(5));
    assert_eq!(row.output_tokens, Some(1));
}

#[tokio::test]
async fn buffered_request_against_anthropic_upstream() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg", "type": "message", "role": "assistant", "model": "claude",
            "content": [{"type": "text", "text": "bonjour"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 8, "output_tokens": 2}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let proxy = proxy_for(anthropic_only("anth", &server)).await;

    let r = post(&proxy, json!({"model": "claude", "input": "hi"})).await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["output_text"], "bonjour");
    assert_eq!(body["usage"]["output_tokens"], 2);
}

#[tokio::test]
async fn streaming_request_emits_responses_events_and_logs_usage() {
    let server = MockServer::start().await;
    let sse = [
        json!({"id": "c", "created": 1, "choices": [{"index": 0, "delta": {"role": "assistant", "content": "Hel"}}]}),
        json!({"id": "c", "choices": [{"index": 0, "delta": {"content": "lo"}}]}),
        json!({"id": "c", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
        json!({"id": "c", "choices": [], "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6}}),
    ]
    .iter()
    .map(|c| format!("data: {c}\n\n"))
    .collect::<String>()
        + "data: [DONE]\n\n";
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .and(matchers::body_partial_json(json!({
            "stream": true, "stream_options": {"include_usage": true}
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;
    let proxy = proxy_for(openai_only("oai", &server)).await;

    let r = post(
        &proxy,
        json!({"model": "glm-5", "input": "hi", "stream": true}),
    )
    .await;
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    let text = r.text().await.unwrap();
    let events: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("event: "))
        .collect();
    assert_eq!(events.first(), Some(&"response.created"));
    assert_eq!(events.last(), Some(&"response.completed"));
    assert!(text.contains(r#""delta":"Hel""#), "{text}");
    assert!(
        !text.contains("chat.completion"),
        "no raw chat chunks leak: {text}"
    );

    let row = logged_row(&proxy).await;
    assert_eq!(row.status, "completed");
    assert_eq!(row.input_tokens, Some(4));
    assert_eq!(row.output_tokens, Some(2));
}

#[tokio::test]
async fn upstream_error_passes_through_untranslated() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"error": {"message": "bad key"}})),
        )
        .mount(&server)
        .await;
    let proxy = proxy_for(openai_only("oai", &server)).await;

    for stream in [false, true] {
        let r = post(
            &proxy,
            json!({"model": "m", "input": "hi", "stream": stream}),
        )
        .await;
        assert_eq!(r.status(), 401);
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["error"]["message"], "bad key");
    }
}

#[tokio::test]
async fn unsupported_request_is_400() {
    let server = MockServer::start().await;
    let proxy = proxy_for(openai_only("oai", &server)).await;
    let r = post(
        &proxy,
        json!({"model": "m", "input": "hi", "previous_response_id": "resp_1"}),
    )
    .await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("previous_response_id"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn untranslatable_upstream_body_is_a_bad_gateway() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;
    let proxy = proxy_for(openai_only("oai", &server)).await;

    let r = post(&proxy, json!({"model": "glm-5", "input": "hi"})).await;
    assert_eq!(r.status(), 502);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["type"], "upstream_error");
}
