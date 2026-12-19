//! `GET /metrics` — Prometheus exposition behind the loopback host guard.

mod common;

use serde_json::json;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

#[tokio::test]
async fn metrics_reflect_served_requests() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "m", "type": "message", "role": "assistant", "content": [],
            "model": "glm-5", "stop_reason": "end_turn",
            "usage": {"input_tokens": 11, "output_tokens": 3}
        })))
        .mount(&server)
        .await;
    let mut cfg = common::config(vec![common::credential("zai", &server.uri())], vec![]);
    cfg.models = vec![common::model("smart", "zai", "glm-5")];
    let proxy = common::start_with_config(cfg).await;

    let r = reqwest::Client::new()
        .post(format!("{proxy}/v1/messages"))
        .json(&json!({"model": "smart", "max_tokens": 5, "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);

    let mut text = String::new();
    for _ in 0..50 {
        let r = reqwest::get(format!("{proxy}/metrics")).await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(
            r.headers()["content-type"],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        text = r.text().await.unwrap();
        if text.contains("status=\"completed\"") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        text.contains(
            "cli_router_requests_total{provider=\"zai\",model=\"glm-5\",status=\"completed\"} 1"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "cli_router_tokens_total{provider=\"zai\",model=\"glm-5\",type=\"input\"} 11"
        )
    );
}

#[tokio::test]
async fn metrics_reject_a_foreign_host() {
    let proxy = common::start_with_config(common::config_with_models()).await;
    let r = reqwest::Client::new()
        .get(format!("{proxy}/metrics"))
        .header("host", "evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}
