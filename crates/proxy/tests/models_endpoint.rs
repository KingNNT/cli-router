//! `GET /v1/models` — every model entry name (exact and wildcard), in OpenAI
//! and Anthropic list shapes, served on the data plane (no loopback host
//! guard).

mod common;

use serde_json::{Value, json};

#[tokio::test]
async fn lists_models_in_openai_shape_by_default() {
    let base = common::start_with_config(common::config_with_models()).await;
    let body: Value = reqwest::get(format!("{base}/v1/models"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body,
        json!({
            "object": "list",
            "data": [
                {"id": "smart", "object": "model", "created": 0, "owned_by": "cli-router"},
                {"id": "glm-5", "object": "model", "created": 0, "owned_by": "cli-router"},
                {"id": "*", "object": "model", "created": 0, "owned_by": "cli-router"},
            ]
        })
    );
}

#[tokio::test]
async fn lists_models_in_anthropic_shape_with_version_header() {
    let base = common::start_with_config(common::config_with_models()).await;
    let body: Value = reqwest::Client::new()
        .get(format!("{base}/v1/models"))
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body,
        json!({
            "data": [
                {"type": "model", "id": "smart", "display_name": "smart",
                 "created_at": "1970-01-01T00:00:00Z"},
                {"type": "model", "id": "glm-5", "display_name": "glm-5",
                 "created_at": "1970-01-01T00:00:00Z"},
                {"type": "model", "id": "*", "display_name": "*",
                 "created_at": "1970-01-01T00:00:00Z"},
            ],
            "has_more": false,
            "first_id": "smart",
            "last_id": "*",
        })
    );
}

#[tokio::test]
async fn models_reflect_config_changes_without_restart() {
    let base = common::start_with_config(common::config_with_models()).await;
    let c = reqwest::Client::new();
    let r = c
        .put(format!("{base}/admin/models"))
        .json(&json!({"models": [{"name": "fresh",
            "targets": [{"credential": "base", "model": "m"}]}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let body: Value = reqwest::get(format!("{base}/v1/models"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    // `PUT /admin/models` replaces the whole list.
    assert_eq!(ids, vec!["fresh"]);
}

#[tokio::test]
async fn models_endpoint_is_not_behind_the_admin_host_guard() {
    let base = common::start_with_config(common::config_with_models()).await;
    let r = reqwest::Client::new()
        .get(format!("{base}/v1/models"))
        .header("host", "proxy.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}
