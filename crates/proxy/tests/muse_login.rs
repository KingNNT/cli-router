//! Muse Code device login, end to end against a mocked Meta: start → pending
//! → approved → minted key stored on the credential as `bearer` and persisted.

use std::sync::{Arc, RwLock};

use proxy::adapters::oauth::muse::{MuseEndpoints, MuseSessionStore};
use proxy::adapters::providers::AuthHeader;
use proxy::adapters::providers::LiveProvider;
use proxy::adapters::providers::upstream::{Quirks, UpstreamProvider};
use proxy::adapters::storage::db_config::DbConfigRepository;
use proxy::application::ports::{ConfigRepository, Provider};
use proxy::application::use_cases::{CompleteMuseLogin, StartMuseLogin};
use proxy::config::{AuthConfig, Config, ProviderKind};
use proxy_admin_api::{AuthPayload, CompleteOAuthRequest};
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "LLM|1031|abcdefghijKLMNOP_qr-st";

struct Harness {
    start: StartMuseLogin,
    complete: CompleteMuseLogin,
    config: Arc<RwLock<Config>>,
    repo: Arc<dyn ConfigRepository>,
}

fn harness(server: &MockServer) -> Harness {
    let endpoints = MuseEndpoints {
        device_authorization: format!("{}/device/authorization/", server.uri()),
        device_token: format!("{}/device/token/", server.uri()),
        key: format!("{}/muse-code/key", server.uri()),
    };
    let config: Config = serde_json::from_value(json!({
        "credentials": [{
            "name": "muse",
            "kind": "muse",
            "anthropic_base_url": "https://api.meta.ai",
            "openai_base_url": "https://api.meta.ai/v1"
        }]
    }))
    .unwrap();
    let config = Arc::new(RwLock::new(config));
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    proxy::adapters::storage::ensure_current(&conn).unwrap();
    let repo: Arc<dyn ConfigRepository> =
        Arc::new(DbConfigRepository::new(conn, ":memory:".to_string()));
    let http = reqwest::Client::new();
    let stub: Arc<dyn Provider> = Arc::new(UpstreamProvider::new(
        "stub".into(),
        Some("http://127.0.0.1:1".into()),
        None,
        AuthHeader::Passthrough,
        Quirks::none(),
        http.clone(),
    ));
    let live = Arc::new(LiveProvider::new(
        stub,
        Arc::new(proxy::adapters::quota::NoopQuota),
    ));
    let sessions = Arc::new(MuseSessionStore::new());
    Harness {
        start: StartMuseLogin::new(sessions.clone(), endpoints.clone(), http.clone()),
        complete: CompleteMuseLogin::new(
            sessions,
            endpoints,
            http,
            config.clone(),
            repo.clone(),
            live,
        ),
        config,
        repo,
    }
}

async fn mount_device_authorization(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/device/authorization/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "dev-1",
            "user_code": "ABCD-EFGH",
            "verification_uri": "https://auth.meta.com/oauth/device/",
            "interval": 5,
            "expires_in": 900
        })))
        .mount(server)
        .await;
}

fn complete_req(state_id: &str, credential: &str) -> CompleteOAuthRequest {
    CompleteOAuthRequest {
        state_id: state_id.into(),
        code: String::new(),
        credential_name: credential.into(),
    }
}

#[tokio::test]
async fn pending_then_approved_stores_minted_key_as_bearer() {
    let server = MockServer::start().await;
    mount_device_authorization(&server).await;
    Mock::given(method("POST"))
        .and(path("/device/token/"))
        .respond_with(
            ResponseTemplate::new(400).set_body_json(json!({"error": "authorization_pending"})),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/device/token/"))
        .and(body_string_contains("device_code=dev-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "acct"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/muse-code/key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"api_key": KEY})))
        .expect(1)
        .mount(&server)
        .await;
    let h = harness(&server);

    let started = h.start.execute().await.unwrap();
    assert_eq!(started.user_code.as_deref(), Some("ABCD-EFGH"));
    assert_eq!(
        started.authorization_url,
        "https://auth.meta.com/oauth/device/"
    );

    let first = h
        .complete
        .execute(complete_req(&started.state_id, "muse"))
        .await;
    assert!(!first.success);
    assert!(first.pending, "first poll should be pending: {first:?}");

    let second = h
        .complete
        .execute(complete_req(&started.state_id, "muse"))
        .await;
    assert!(second.success, "{second:?}");
    assert!(!second.pending);
    let payload = second.config.expect("config snapshot");
    assert!(matches!(
        &payload.credentials[0].auth,
        AuthPayload::Bearer { value } if value == KEY
    ));

    let live_auth = h.config.read().unwrap().credentials[0].auth.clone();
    assert!(matches!(&live_auth, AuthConfig::Bearer { value } if value == KEY));
    let saved = h.repo.load().unwrap();
    assert_eq!(saved.credentials[0].kind, ProviderKind::Muse);
    assert!(matches!(&saved.credentials[0].auth, AuthConfig::Bearer { value } if value == KEY));

    // The session is spent: a third call cannot mint again.
    let third = h
        .complete
        .execute(complete_req(&started.state_id, "muse"))
        .await;
    assert!(!third.success && !third.pending);
}

#[tokio::test]
async fn denied_login_fails_and_forgets_the_session() {
    let server = MockServer::start().await;
    mount_device_authorization(&server).await;
    Mock::given(method("POST"))
        .and(path("/device/token/"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "access_denied"})))
        .mount(&server)
        .await;
    let h = harness(&server);
    let started = h.start.execute().await.unwrap();

    let resp = h
        .complete
        .execute(complete_req(&started.state_id, "muse"))
        .await;
    assert!(!resp.success && !resp.pending);
    assert!(resp.error.unwrap().contains("denied"));

    let again = h
        .complete
        .execute(complete_req(&started.state_id, "muse"))
        .await;
    assert!(again.error.unwrap().contains("start a new one"));
    assert!(matches!(
        h.config.read().unwrap().credentials[0].auth,
        AuthConfig::Passthrough
    ));
}

#[tokio::test]
async fn unknown_credential_is_rejected_before_polling() {
    let server = MockServer::start().await;
    mount_device_authorization(&server).await;
    Mock::given(method("POST"))
        .and(path("/device/token/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "acct"})))
        .expect(0)
        .mount(&server)
        .await;
    let h = harness(&server);
    let started = h.start.execute().await.unwrap();
    let resp = h
        .complete
        .execute(complete_req(&started.state_id, "nope"))
        .await;
    assert!(!resp.success);
    assert!(resp.error.unwrap().contains("not in current config"));
}

#[tokio::test]
async fn start_reports_meta_failure() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/device/authorization/"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let err = harness(&server).start.execute().await.unwrap_err();
    assert!(err.contains("HTTP 503"), "{err}");
}
