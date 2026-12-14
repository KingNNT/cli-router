//! Router retries (transient upstream failures) and per-attempt timeout.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::HeaderMap;
use proxy::adapters::providers::build_from_config;
use proxy::adapters::quota::InMemoryQuota;
use proxy::application::errors::ProxyError;
use proxy::application::ports::{QuotaPort, UpstreamResponse};
use proxy::config::{
    AuthConfig, Config, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, RouterSettings, RoutingStrategy, ThinkingLevel,
};
use serde_json::json;
use wiremock::{Mock, MockServer, Respond, ResponseTemplate, matchers};

fn ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "msg", "type": "message", "role": "assistant", "content": [],
        "model": "m", "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }))
}

/// Answers the first `failures` requests with `fail`, then 200.
struct FlakyThen {
    failures: usize,
    fail: ResponseTemplate,
    seen: std::sync::atomic::AtomicUsize,
}

impl Respond for FlakyThen {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let n = self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n < self.failures {
            self.fail.clone()
        } else {
            ok()
        }
    }
}

async fn server_with(responder: impl Respond + 'static) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(responder)
        .mount(&server)
        .await;
    server
}

fn credential(name: &str, server: &MockServer) -> CredentialConfig {
    CredentialConfig {
        name: name.into(),
        mode: ProviderMode::Enabled,
        kind: ProviderKind::Anthropic,
        auth: AuthConfig::Passthrough,
        anthropic_base_url: Some(server.uri()),
        openai_base_url: None,
        format_mode: FormatMode::Both,
        thinking_mode: proxy::config::ThinkingMode::SplitOnly,
        max_concurrent: None,
        sanitize_empty_tools: false,
    }
}

fn config(
    credentials: Vec<CredentialConfig>,
    strategy: RoutingStrategy,
    router: RouterSettings,
) -> Config {
    let targets = credentials
        .iter()
        .map(|c| ModelTarget {
            credential: c.name.clone(),
            model: "*".into(),
            thinking_level: ThinkingLevel::Unset,
            thinking_force: false,
            format: None,
        })
        .collect();
    let cfg = Config {
        port: 0,
        proxy_db: Default::default(),
        pricing_db: Default::default(),
        models: vec![ModelEntry {
            name: "*".into(),
            strategy,
            targets,
        }],
        credentials,
        affinity: proxy::config::AffinityConfig {
            enabled: false,
            headers: vec![],
        },
        quota: vec![],
        router,
    };
    cfg.validate().unwrap();
    cfg
}

fn retries(n: u32) -> RouterSettings {
    RouterSettings {
        num_retries: n,
        request_timeout_secs: None,
    }
}

async fn send(cfg: &Config) -> Result<UpstreamResponse, ProxyError> {
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let router = build_from_config(cfg, reqwest::Client::new(), quota).unwrap();
    let body = Bytes::from_static(br#"{"model":"m","max_tokens":5,"messages":[]}"#);
    router
        .forward("/v1/messages", &HeaderMap::new(), body, false)
        .await
}

fn status(r: &UpstreamResponse) -> u16 {
    match r {
        UpstreamResponse::Buffered { status, .. } | UpstreamResponse::Streaming { status, .. } => {
            *status
        }
    }
}

async fn hits(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn no_retry_by_default() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(503),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        RouterSettings::default(),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 503);
    assert_eq!(hits(&server).await, 1);
}

#[tokio::test]
async fn retries_buffered_503_then_succeeds() {
    let server = server_with(FlakyThen {
        failures: 2,
        fail: ResponseTemplate::new(503),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(2),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 200);
    assert_eq!(hits(&server).await, 3);
}

#[tokio::test]
async fn retries_are_capped_and_return_the_last_response() {
    let server = server_with(FlakyThen {
        failures: 10,
        fail: ResponseTemplate::new(529),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(1),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 529);
    assert_eq!(hits(&server).await, 2);
}

#[tokio::test]
async fn does_not_retry_400() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(400),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(3),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 400);
    assert_eq!(hits(&server).await, 1);
}

#[tokio::test]
async fn retries_a_429_honouring_a_short_retry_after() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(429).insert_header("retry-after", "1"),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(1),
    );
    let started = std::time::Instant::now();
    assert_eq!(status(&send(&cfg).await.unwrap()), 200);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "waited for retry-after"
    );
    assert_eq!(hits(&server).await, 2);
}

#[tokio::test]
async fn retry_after_above_cap_is_returned() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(429).insert_header("retry-after", "120"),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(3),
    );
    let resp = send(&cfg).await.unwrap();
    assert_eq!(status(&resp), 429);
    assert_eq!(hits(&server).await, 1);
}

#[tokio::test]
async fn timeout_fails_over_to_next_target() {
    let slow = server_with(ok().set_delay(Duration::from_secs(5))).await;
    let fast = server_with(ok()).await;
    let cfg = config(
        vec![credential("slow", &slow), credential("fast", &fast)],
        RoutingStrategy::Failover,
        RouterSettings {
            num_retries: 0,
            request_timeout_secs: Some(1),
        },
    );
    let started = std::time::Instant::now();
    assert_eq!(status(&send(&cfg).await.unwrap()), 200);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(hits(&fast).await, 1);
}

#[tokio::test]
async fn timeout_on_last_target_is_an_upstream_timeout() {
    let slow = server_with(ok().set_delay(Duration::from_secs(5))).await;
    let cfg = config(
        vec![credential("slow", &slow)],
        RoutingStrategy::Failover,
        RouterSettings {
            num_retries: 0,
            request_timeout_secs: Some(1),
        },
    );
    match send(&cfg).await {
        Err(ProxyError::UpstreamTimeout { provider, secs }) => {
            assert_eq!(provider, "slow");
            assert_eq!(secs, 1);
        }
        Err(other) => panic!("expected UpstreamTimeout, got {other:?}"),
        Ok(_) => panic!("expected UpstreamTimeout, got a response"),
    }
}

#[tokio::test]
async fn count_tokens_is_not_retried() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(503),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::Failover,
        retries(3),
    );
    let quota: Arc<dyn QuotaPort> = Arc::new(InMemoryQuota::new(vec![]));
    let router = build_from_config(&cfg, reqwest::Client::new(), quota).unwrap();
    let body = Bytes::from_static(br#"{"model":"m","messages":[]}"#);
    let resp = router
        .forward("/v1/messages/count_tokens", &HeaderMap::new(), body, false)
        .await
        .unwrap();
    assert_eq!(status(&resp), 503);
    assert_eq!(hits(&server).await, 1);
}

/// Upstream that sends response headers at once and the body `delay` later.
async fn slow_body_server(delay: Duration) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let body = serde_json::to_vec(&json!({
                    "id": "msg", "type": "message", "role": "assistant", "content": [],
                    "model": "m", "stop_reason": "end_turn",
                    "usage": {"input_tokens": 1, "output_tokens": 1}
                }))
                .unwrap();
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(delay).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    (format!("http://{addr}"), hits)
}

#[tokio::test]
async fn timeout_does_not_cut_a_buffered_body_after_headers() {
    let (uri, hits) = slow_body_server(Duration::from_secs(2)).await;
    let mut cred = credential("slow", &MockServer::start().await);
    cred.anthropic_base_url = Some(uri);
    let cfg = config(
        vec![cred],
        RoutingStrategy::Failover,
        RouterSettings {
            num_retries: 2,
            request_timeout_secs: Some(1),
        },
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 200);
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn round_robin_last_5xx_is_returned_and_retried() {
    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(500),
        seen: Default::default(),
    })
    .await;
    // Without retries the client sees the upstream's own 500, not a
    // "rate limited" 429 invented by the pool.
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::RoundRobin,
        RouterSettings::default(),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 500);
    assert_eq!(hits(&server).await, 1);

    let server = server_with(FlakyThen {
        failures: 1,
        fail: ResponseTemplate::new(500),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::RoundRobin,
        retries(1),
    );
    assert_eq!(status(&send(&cfg).await.unwrap()), 200);
    assert_eq!(hits(&server).await, 2);
}

#[tokio::test]
async fn round_robin_all_429_is_still_rate_limited() {
    let server = server_with(FlakyThen {
        failures: 10,
        fail: ResponseTemplate::new(429).insert_header("retry-after", "30"),
        seen: Default::default(),
    })
    .await;
    let cfg = config(
        vec![credential("p", &server)],
        RoutingStrategy::RoundRobin,
        retries(2),
    );
    match send(&cfg).await {
        Err(ProxyError::UpstreamRateLimited { .. }) => {}
        Err(other) => panic!("unexpected error {other:?}"),
        Ok(r) => panic!("unexpected status {}", status(&r)),
    }
    assert_eq!(hits(&server).await, 1, "a cooling pool is not retried");
}
