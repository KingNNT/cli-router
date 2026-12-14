//! Meta Muse Code device login.
//!
//! Flow: device authorization → user approves at `auth.meta.com` with the
//! Meta account they use on the web → token poll returns an *account* token
//! → that token mints a long-lived Muse Code API key (`LLM|<id>|<secret>`)
//! billed to the subscription. Only the minted key is kept; the account token
//! cannot call models and Meta rejects refresh grants on this client.
//!
//! Endpoints and field names come from the third-party `opencodex` project
//! (`src/oauth/meta-muse-device.ts`), not Meta documentation. `CLIENT_ID` is
//! Muse Code's own public client.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use thiserror::Error;

pub const CLIENT_ID: &str = "1031625952748946";
const API_VERSION: &str = "1.0.0";
/// `auth.meta.com` answers requests without a `User-Agent` (reqwest sends
/// none) with its HTML login page instead of JSON.
const USER_AGENT: &str = concat!("cli-router/", env!("CARGO_PKG_VERSION"));
const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
const VERIFICATION_FALLBACK_URL: &str = "https://auth.meta.com/oauth/device/";
const DEFAULT_FLOW_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_FLOW_TTL: Duration = Duration::from_secs(30 * 60);

/// Upstream URLs, overridable so tests can point at a mock server.
#[derive(Debug, Clone)]
pub struct MuseEndpoints {
    pub device_authorization: String,
    pub device_token: String,
    pub key: String,
}

impl Default for MuseEndpoints {
    fn default() -> Self {
        Self {
            device_authorization: "https://auth.meta.com/oidc/device/authorization/".into(),
            device_token: "https://auth.meta.com/oidc/device/token/".into(),
            key: "https://api.meta.ai/muse-code/key".into(),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MuseLoginError {
    #[error("unknown or finished login — start a new one")]
    UnknownSession,
    #[error("Muse login transport: {0}")]
    Transport(String),
    #[error("Muse {step} failed: HTTP {status}")]
    Upstream { step: &'static str, status: u16 },
    #[error("Muse {0} response unreadable")]
    Decode(&'static str),
    #[error("Muse login was denied in the browser")]
    Denied,
    #[error("Muse login code expired — start the login again")]
    Expired,
    #[error("this Meta account has no active Muse Code subscription{}", .0.as_deref().map(|u| format!(" — subscribe at {u}")).unwrap_or_default())]
    PaymentRequired(Option<String>),
}

/// What the user needs to approve the login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    /// `verification_uri_complete` when Meta sends one (code prefilled),
    /// otherwise the plain verification page.
    pub verification_url: String,
    pub expires_in: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollOutcome {
    /// User has not approved yet (`authorization_pending` / `slow_down`).
    Pending,
    /// Approved: the account token, used only to mint the API key.
    Approved(String),
}

#[derive(Deserialize)]
struct DeviceAuthorizationResponse {
    #[serde(default)]
    device_code: Option<String>,
    #[serde(default)]
    user_code: Option<String>,
    #[serde(default)]
    verification_uri: Option<String>,
    #[serde(default)]
    verification_uri_complete: Option<String>,
    #[serde(default)]
    expires_in: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct KeyResponse {
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    require_payment: Option<bool>,
    #[serde(default)]
    action_url: Option<String>,
    #[serde(default)]
    require_payment_action_url: Option<String>,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn transport(e: reqwest::Error) -> MuseLoginError {
    MuseLoginError::Transport(e.to_string())
}

pub async fn start_device(
    http: &reqwest::Client,
    endpoints: &MuseEndpoints,
) -> Result<DeviceAuthorization, MuseLoginError> {
    let resp = http
        .post(&endpoints.device_authorization)
        .header("accept", "application/json")
        .header("user-agent", USER_AGENT)
        .header("x-api-version", API_VERSION)
        .form(&[("client_id", CLIENT_ID)])
        .send()
        .await
        .map_err(transport)?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(MuseLoginError::Upstream {
            step: "device authorization",
            status,
        });
    }
    let body: DeviceAuthorizationResponse = resp
        .json()
        .await
        .map_err(|_| MuseLoginError::Decode("device authorization"))?;
    let (Some(device_code), Some(user_code)) =
        (non_empty(body.device_code), non_empty(body.user_code))
    else {
        return Err(MuseLoginError::Decode("device authorization"));
    };
    let verification_url = non_empty(body.verification_uri_complete)
        .or_else(|| non_empty(body.verification_uri))
        .unwrap_or_else(|| VERIFICATION_FALLBACK_URL.to_string());
    let expires_in = body
        .expires_in
        .as_ref()
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|&s| s > 0)
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_FLOW_TTL)
        .min(MAX_FLOW_TTL);
    Ok(DeviceAuthorization {
        device_code,
        user_code,
        verification_url,
        expires_in,
    })
}

/// One poll of the token endpoint. The caller decides when to poll again.
pub async fn poll_token(
    http: &reqwest::Client,
    endpoints: &MuseEndpoints,
    device_code: &str,
) -> Result<PollOutcome, MuseLoginError> {
    let resp = http
        .post(&endpoints.device_token)
        .header("accept", "application/json")
        .header("user-agent", USER_AGENT)
        .header("x-api-version", API_VERSION)
        .form(&[
            ("client_id", CLIENT_ID),
            ("device_code", device_code),
            ("grant_type", DEVICE_GRANT_TYPE),
        ])
        .send()
        .await
        .map_err(transport)?;
    let status = resp.status().as_u16();
    if status == 429 {
        return Ok(PollOutcome::Pending);
    }
    let body: Option<TokenResponse> = resp.json().await.ok();
    if (200..300).contains(&status) {
        return body
            .and_then(|b| non_empty(b.access_token))
            .map(PollOutcome::Approved)
            .ok_or(MuseLoginError::Decode("device token"));
    }
    match body
        .and_then(|b| b.error)
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("authorization_pending" | "slow_down") => Ok(PollOutcome::Pending),
        Some("access_denied") => Err(MuseLoginError::Denied),
        Some("expired_token") => Err(MuseLoginError::Expired),
        _ => Err(MuseLoginError::Upstream {
            step: "device token poll",
            status,
        }),
    }
}

/// Exchange the account token for the subscription's API key.
pub async fn mint_key(
    http: &reqwest::Client,
    endpoints: &MuseEndpoints,
    account_token: &str,
) -> Result<String, MuseLoginError> {
    let resp = http
        .post(&endpoints.key)
        .header("accept", "application/json")
        .header("user-agent", USER_AGENT)
        .header("x-api-version", API_VERSION)
        .bearer_auth(account_token)
        .json(&serde_json::json!({ "onboard": true }))
        .send()
        .await
        .map_err(transport)?;
    let status = resp.status().as_u16();
    // Never echo the body on failure: it can carry the key.
    if !(200..300).contains(&status) {
        return Err(MuseLoginError::Upstream {
            step: "key exchange",
            status,
        });
    }
    let body: KeyResponse = resp
        .json()
        .await
        .map_err(|_| MuseLoginError::Decode("key exchange"))?;
    if let Some(key) = non_empty(body.api_key).filter(|k| is_muse_key(k)) {
        return Ok(key);
    }
    if body.require_payment == Some(true) {
        return Err(MuseLoginError::PaymentRequired(
            non_empty(body.action_url).or_else(|| non_empty(body.require_payment_action_url)),
        ));
    }
    Err(MuseLoginError::Decode("key exchange"))
}

/// `LLM|<digits>|<token of 10+ url-safe chars>`.
pub fn is_muse_key(k: &str) -> bool {
    let mut parts = k.splitn(3, '|');
    let (Some("LLM"), Some(id), Some(secret)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && secret.len() >= 10
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone)]
struct PendingLogin {
    device_code: String,
    deadline: Instant,
}

/// Pending device logins keyed by a random session id. Lives only as long as
/// the daemon; capped at 32 entries.
#[derive(Default)]
pub struct MuseSessionStore {
    inner: Mutex<HashMap<String, PendingLogin>>,
}

impl MuseSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember a started login and return its session id.
    pub fn insert(&self, auth: &DeviceAuthorization) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let mut g = self.inner.lock().expect("muse sessions mutex poisoned");
        let now = Instant::now();
        g.retain(|_, p| p.deadline > now);
        if g.len() >= 32
            && let Some(stale) = g.keys().next().cloned()
        {
            g.remove(&stale);
        }
        g.insert(
            id.clone(),
            PendingLogin {
                device_code: auth.device_code.clone(),
                deadline: now + auth.expires_in,
            },
        );
        id
    }

    /// The device code for a live session, or the reason there is none.
    pub fn device_code(&self, id: &str) -> Result<String, MuseLoginError> {
        let mut g = self.inner.lock().expect("muse sessions mutex poisoned");
        match g.get(id) {
            None => Err(MuseLoginError::UnknownSession),
            Some(p) if p.deadline <= Instant::now() => {
                g.remove(id);
                Err(MuseLoginError::Expired)
            }
            Some(p) => Ok(p.device_code.clone()),
        }
    }

    pub fn remove(&self, id: &str) {
        self.inner
            .lock()
            .expect("muse sessions mutex poisoned")
            .remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, header, header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "LLM|123456|abcDEF_ghi-jkl";

    fn endpoints(server: &MockServer) -> MuseEndpoints {
        MuseEndpoints {
            device_authorization: format!("{}/device/authorization/", server.uri()),
            device_token: format!("{}/device/token/", server.uri()),
            key: format!("{}/muse-code/key", server.uri()),
        }
    }

    #[test]
    fn muse_key_shape() {
        assert!(is_muse_key(KEY));
        assert!(!is_muse_key("LLM|12a|abcdefghijkl"));
        assert!(!is_muse_key("LLM|123|short"));
        assert!(!is_muse_key("sk-abcdefghijklmnop"));
        assert!(!is_muse_key("LLM|123|abc def ghij"));
    }

    #[tokio::test]
    async fn start_device_prefers_complete_uri_and_sends_client_id() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device/authorization/"))
            .and(header_exists("user-agent"))
            .and(header("x-api-version", "1.0.0"))
            .and(body_string_contains(format!("client_id={CLIENT_ID}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_code": "dev-1",
                "user_code": "ABCD-EFGH",
                "verification_uri": "https://auth.meta.com/oauth/device/",
                "verification_uri_complete": "https://auth.meta.com/oauth/device/?code=ABCD-EFGH",
                "interval": 5,
                "expires_in": "600"
            })))
            .mount(&server)
            .await;
        let got = start_device(&reqwest::Client::new(), &endpoints(&server))
            .await
            .unwrap();
        assert_eq!(got.device_code, "dev-1");
        assert_eq!(got.user_code, "ABCD-EFGH");
        assert_eq!(
            got.verification_url,
            "https://auth.meta.com/oauth/device/?code=ABCD-EFGH"
        );
        assert_eq!(got.expires_in, Duration::from_secs(600));
    }

    #[tokio::test]
    async fn start_device_falls_back_to_default_page() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device/authorization/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_code": "dev-1", "user_code": "XYZ"
            })))
            .mount(&server)
            .await;
        let got = start_device(&reqwest::Client::new(), &endpoints(&server))
            .await
            .unwrap();
        assert_eq!(got.verification_url, VERIFICATION_FALLBACK_URL);
        assert_eq!(got.expires_in, DEFAULT_FLOW_TTL);
    }

    #[tokio::test]
    async fn start_device_rejects_missing_codes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device/authorization/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let err = start_device(&reqwest::Client::new(), &endpoints(&server))
            .await
            .unwrap_err();
        assert_eq!(err, MuseLoginError::Decode("device authorization"));
    }

    async fn poll_with(
        status: u16,
        body: serde_json::Value,
    ) -> Result<PollOutcome, MuseLoginError> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device/token/"))
            .and(header_exists("user-agent"))
            .and(body_string_contains("device_code=dev-1"))
            .and(body_string_contains(
                "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code",
            ))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        poll_token(&reqwest::Client::new(), &endpoints(&server), "dev-1").await
    }

    #[tokio::test]
    async fn poll_maps_every_outcome() {
        use serde_json::json;
        assert_eq!(
            poll_with(200, json!({"access_token": "acct"})).await,
            Ok(PollOutcome::Approved("acct".into()))
        );
        assert_eq!(
            poll_with(400, json!({"error": "authorization_pending"})).await,
            Ok(PollOutcome::Pending)
        );
        assert_eq!(
            poll_with(400, json!({"error": "slow_down"})).await,
            Ok(PollOutcome::Pending)
        );
        assert_eq!(poll_with(429, json!({})).await, Ok(PollOutcome::Pending));
        assert_eq!(
            poll_with(400, json!({"error": "access_denied"})).await,
            Err(MuseLoginError::Denied)
        );
        assert_eq!(
            poll_with(400, json!({"error": "expired_token"})).await,
            Err(MuseLoginError::Expired)
        );
        assert_eq!(
            poll_with(500, json!({"error": "boom"})).await,
            Err(MuseLoginError::Upstream {
                step: "device token poll",
                status: 500
            })
        );
        assert_eq!(
            poll_with(200, json!({})).await,
            Err(MuseLoginError::Decode("device token"))
        );
    }

    async fn mint_with(status: u16, body: serde_json::Value) -> Result<String, MuseLoginError> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/muse-code/key"))
            .and(header_exists("user-agent"))
            .and(header("authorization", "Bearer acct"))
            .and(body_string_contains("\"onboard\":true"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        mint_key(&reqwest::Client::new(), &endpoints(&server), "acct").await
    }

    #[tokio::test]
    async fn mint_returns_key_or_explains_why_not() {
        use serde_json::json;
        assert_eq!(
            mint_with(200, json!({"api_key": KEY})).await,
            Ok(KEY.into())
        );
        assert_eq!(
            mint_with(
                200,
                json!({"require_payment": true, "action_url": "https://pay"})
            )
            .await,
            Err(MuseLoginError::PaymentRequired(Some("https://pay".into())))
        );
        assert_eq!(
            mint_with(200, json!({"api_key": "not-a-key"})).await,
            Err(MuseLoginError::Decode("key exchange"))
        );
        assert_eq!(
            mint_with(403, json!({"api_key": KEY})).await,
            Err(MuseLoginError::Upstream {
                step: "key exchange",
                status: 403
            })
        );
    }

    #[test]
    fn session_store_expires_and_forgets() {
        let store = MuseSessionStore::new();
        let live = store.insert(&DeviceAuthorization {
            device_code: "dev-1".into(),
            user_code: "U".into(),
            verification_url: "u".into(),
            expires_in: Duration::from_secs(60),
        });
        assert_eq!(store.device_code(&live), Ok("dev-1".into()));
        let dead = store.insert(&DeviceAuthorization {
            device_code: "dev-2".into(),
            user_code: "U".into(),
            verification_url: "u".into(),
            expires_in: Duration::ZERO,
        });
        assert_eq!(store.device_code(&dead), Err(MuseLoginError::Expired));
        assert_eq!(
            store.device_code(&dead),
            Err(MuseLoginError::UnknownSession)
        );
        store.remove(&live);
        assert_eq!(
            store.device_code(&live),
            Err(MuseLoginError::UnknownSession)
        );
    }
}
