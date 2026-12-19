//! `/admin/*` and `/auth/*`: sessions, the permission map, login limits,
//! and the access API (keys, users, roles).

mod common;

use std::sync::Arc;

use hub::adapters::auth::RandomTokens;
use hub::adapters::storage::memory_auth::InMemoryAuthRepository;
use hub::application::ProxyError;
use hub::application::auth::{NewUser, PasswordHasher};
use hub::frameworks::access::Access;
use reqwest::StatusCode;
use serde_json::{Value, json};
use shared::adapters::clock::SystemClock;

struct PlainHasher;

impl PasswordHasher for PlainHasher {
    fn hash(&self, password: &str) -> Result<String, ProxyError> {
        Ok(format!("plain:{password}"))
    }
    fn verify(&self, password: &str, hash: &str) -> bool {
        hash == format!("plain:{password}")
    }
}

const PASSWORD: &str = "correct horse";

struct Hub {
    base: String,
    access: Arc<Access>,
    client: reqwest::Client,
}

async fn hub() -> Hub {
    let repo = Arc::new(InMemoryAuthRepository::new());
    let access = Arc::new(Access::new(
        repo.clone(),
        repo,
        Arc::new(PlainHasher),
        Arc::new(RandomTokens),
        Arc::new(SystemClock),
    ));
    let proxy = common::start_with_access(common::config_with_models(), access.clone()).await;
    Hub {
        base: proxy.base,
        access,
        client: reqwest::Client::new(),
    }
}

impl Hub {
    async fn user(&self, name: &str, roles: &[&str], permissions: &[&str]) {
        self.access
            .users
            .create(NewUser {
                username: name.into(),
                password: PASSWORD.into(),
                roles: roles.iter().map(|s| s.to_string()).collect(),
                permissions: permissions.iter().map(|s| s.to_string()).collect(),
            })
            .await
            .unwrap();
    }

    async fn login_as(&self, name: &str, password: &str, ip: &str) -> reqwest::Response {
        self.client
            .post(format!("{}/auth/login", self.base))
            .header("x-forwarded-for", ip)
            .json(&json!({"username": name, "password": password}))
            .send()
            .await
            .unwrap()
    }

    async fn token(&self, name: &str) -> String {
        let r = self.login_as(name, PASSWORD, "10.0.0.1").await;
        assert_eq!(r.status(), 200);
        let body: Value = r.json().await.unwrap();
        body["token"].as_str().unwrap().to_string()
    }

    fn get(&self, path: &str, token: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base))
            .bearer_auth(token)
    }
}

#[tokio::test]
async fn admin_without_session_is_401() {
    let h = hub().await;
    for path in ["/admin/status", "/admin/config", "/metrics", "/auth/me"] {
        let r = h
            .client
            .get(format!("{}{path}", h.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{path}");
    }
    let r = h
        .get("/admin/status", "not-a-session")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn login_sets_cookie_and_me_works_with_cookie_and_bearer() {
    let h = hub().await;
    h.user("alice", &[], &["usage.read"]).await;
    let r = h.login_as("alice", PASSWORD, "10.0.0.1").await;
    assert_eq!(r.status(), 200);
    let cookie = r
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    for part in [
        "llm_hub_session=",
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
    ] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let body: Value = r.json().await.unwrap();
    let token = body["token"].as_str().unwrap();
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["permissions"], json!(["usage.read"]));

    let pair = cookie.split(';').next().unwrap();
    let me: Value = h
        .client
        .get(format!("{}/auth/me", h.base))
        .header("cookie", pair)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["username"], "alice");
    let r = h.get("/auth/me", token).send().await.unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn logout_invalidates_the_session() {
    let h = hub().await;
    h.user("alice", &[], &["usage.read"]).await;
    let token = h.token("alice").await;
    let r = h
        .client
        .post(format!("{}/auth/logout", h.base))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let cookie = r.headers().get("set-cookie").unwrap().to_str().unwrap();
    assert!(cookie.contains("Max-Age=0"), "{cookie}");
    let r = h.get("/auth/me", &token).send().await.unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn permission_map_is_enforced() {
    let h = hub().await;
    h.user("reader", &[], &["usage.read"]).await;
    let token = h.token("reader").await;
    for path in ["/admin/requests/recent", "/admin/status", "/metrics"] {
        let r = h.get(path, &token).send().await.unwrap();
        assert_eq!(r.status(), 200, "{path}");
    }
    for path in [
        "/admin/config",
        "/admin/account/usage",
        "/admin/users",
        "/admin/keys",
    ] {
        let r = h.get(path, &token).send().await.unwrap();
        assert_eq!(r.status(), 403, "{path}");
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["error"]["type"], "permission_error");
    }
    let r = h
        .client
        .put(format!("{}/admin/models", h.base))
        .bearer_auth(&token)
        .json(&json!({"models": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn login_is_rate_limited_per_username_and_ip() {
    let h = hub().await;
    h.user("admin", &["admin"], &[]).await;
    for i in 0..5 {
        let r = h.login_as("admin", "wrong", &format!("10.0.1.{i}")).await;
        assert_eq!(r.status(), 401);
    }
    let r = h.login_as("admin", PASSWORD, "10.0.2.1").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().get("retry-after").is_some());

    for i in 0..5 {
        let r = h.login_as(&format!("ghost{i}"), "wrong", "10.9.9.9").await;
        assert_eq!(r.status(), 401);
    }
    let r = h.login_as("ghost7", "wrong", "10.9.9.9").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn unknown_user_and_bad_password_bodies_match() {
    let h = hub().await;
    h.user("alice", &[], &[]).await;
    let a: Value = h
        .login_as("alice", "wrong", "10.0.0.1")
        .await
        .json()
        .await
        .unwrap();
    let b: Value = h
        .login_as("mallory", "wrong", "10.0.0.2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(a, b);
}

#[tokio::test]
async fn key_creation_respects_owner_and_secret_shown_once() {
    let h = hub().await;
    h.user("alice", &[], &["keys.manage", "llm.invoke:glm-*"])
        .await;
    let token = h.token("alice").await;
    let create = |permissions: Value| {
        h.client
            .post(format!("{}/admin/keys", h.base))
            .bearer_auth(&token)
            .json(&json!({"name": "ci", "roles": [], "permissions": permissions}))
            .send()
    };
    let r = create(json!(["llm.invoke:*"])).await.unwrap();
    assert_eq!(r.status(), 403);
    let r = create(json!(["llm.invoke:glm-*"])).await.unwrap();
    assert_eq!(r.status(), 201);
    let body: Value = r.json().await.unwrap();
    let secret = body["key"].as_str().unwrap();
    assert!(secret.starts_with("sk-hub-"));
    assert_eq!(body["record"]["prefix"].as_str().unwrap(), &secret[7..15]);

    let list: Value = h
        .get("/admin/keys", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = list.to_string();
    assert!(!text.contains(secret), "{text}");
    assert_eq!(list[0]["permissions"], json!(["llm.invoke:glm-*"]));
    let id = list[0]["id"].as_i64().unwrap();

    let r = h
        .client
        .delete(format!("{}/admin/keys/{id}", h.base))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let list: Value = h
        .get("/admin/keys", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(list[0]["revoked_at_ms"].is_i64());
}

#[tokio::test]
async fn users_and_roles_api_needs_users_manage() {
    let h = hub().await;
    h.user("root", &["admin"], &[]).await;
    h.user("alice", &[], &["usage.read"]).await;
    let alice = h.token("alice").await;
    let r = h.get("/admin/users", &alice).send().await.unwrap();
    assert_eq!(r.status(), 403);

    let root = h.token("root").await;
    let users: Value = h
        .get("/admin/users", &root)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(users.as_array().unwrap().len(), 2);
    let r = h
        .client
        .post(format!("{}/admin/users", h.base))
        .bearer_auth(&root)
        .json(&json!({"username": "bob", "password": "long enough", "roles": [], "permissions": ["usage.read"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let bob: Value = r.json().await.unwrap();
    let r = h
        .client
        .put(format!("{}/admin/users/{}", h.base, bob["id"]))
        .bearer_auth(&root)
        .json(&json!({"is_active": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = h.login_as("bob", "long enough", "10.0.0.5").await;
    assert_eq!(r.status(), 401);

    let r = h
        .client
        .post(format!("{}/admin/roles", h.base))
        .bearer_auth(&root)
        .json(&json!({"name": "reader", "permissions": ["usage.read"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let roles: Value = h
        .get("/admin/roles", &root)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let admin_id = roles
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "admin")
        .unwrap()["id"]
        .clone();
    let r = h
        .client
        .delete(format!("{}/admin/roles/{admin_id}", h.base))
        .bearer_auth(&root)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let catalogue: Value = h
        .get("/admin/permissions", &root)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalogue["names"].as_array().unwrap().len(), 11);
}

#[tokio::test]
async fn healthz_needs_no_auth() {
    let h = hub().await;
    let r = h
        .client
        .get(format!("{}/healthz", h.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "ok");
}

#[tokio::test]
async fn admin_ignores_the_host_header() {
    let h = hub().await;
    h.user("alice", &[], &["usage.read"]).await;
    let token = h.token("alice").await;
    let r = h
        .get("/admin/status", &token)
        .header("host", "hub.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

impl Hub {
    /// One `/v1/messages` call with a fresh key of `name` (the upstream is
    /// unreachable, so the call errors but is still logged).
    async fn call_as(&self, name: &str) -> i64 {
        let user = self
            .access
            .users
            .list()
            .await
            .unwrap()
            .into_iter()
            .find(|u| u.username == name)
            .unwrap();
        let owner = hub::application::auth::Principal {
            user_id: user.id,
            username: user.username,
            api_key_id: None,
            permissions: hub::application::auth::PermissionSet::from_names([
                "llm.invoke:*".to_string()
            ]),
        };
        let (key, view) = self
            .access
            .create_key
            .execute(
                &owner,
                hub::application::auth::NewKey {
                    name: "k".into(),
                    expires_at_ms: None,
                    roles: vec![],
                    permissions: vec!["llm.invoke:*".into()],
                },
            )
            .await
            .unwrap();
        self.client
            .post(format!("{}/v1/messages", self.base))
            .header("x-api-key", key)
            .json(&json!({"model": "glm-5", "max_tokens": 1,
                          "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        view.record.id
    }

    async fn recent(&self, token: &str, query: &str) -> Value {
        self.get(&format!("/admin/requests/recent{query}"), token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn usage_read_sees_only_own_requests() {
    let h = hub().await;
    h.user("alice", &[], &["usage.read", "llm.invoke:*"]).await;
    h.user("bob", &[], &["usage.read", "llm.invoke:*"]).await;
    let alice_key = h.call_as("alice").await;
    h.call_as("alice").await;
    h.call_as("bob").await;
    let token = h.token("alice").await;
    let mine = h.recent(&token, "").await;
    assert_eq!(mine["total_count"], 2);
    assert_eq!(mine["items"].as_array().unwrap().len(), 2);
    let one = h.recent(&token, &format!("?key={alice_key}")).await;
    assert_eq!(one["total_count"], 1);
    assert_eq!(one["items"][0]["api_key_id"], alice_key);
}

#[tokio::test]
async fn usage_read_all_sees_all() {
    let h = hub().await;
    h.user("root", &["admin"], &[]).await;
    h.user("bob", &[], &["llm.invoke:*"]).await;
    h.call_as("bob").await;
    h.call_as("root").await;
    let token = h.token("root").await;
    assert_eq!(h.recent(&token, "").await["total_count"], 2);
}

#[tokio::test]
async fn config_secrets_need_credentials_write() {
    let h = hub().await;
    h.user("viewer", &[], &["credentials.read"]).await;
    h.user("editor", &[], &["credentials.read", "credentials.write"])
        .await;
    let secret = |body: &Value| body["credentials"][0]["auth"]["value"].clone();

    let token = h.token("viewer").await;
    let body: Value = h
        .get("/admin/config", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(secret(&body), json!(""), "viewer sees no secret: {body}");

    let token = h.token("editor").await;
    let body: Value = h
        .get("/admin/config", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(
        secret(&body),
        json!(""),
        "editor round-trips the secret: {body}"
    );
}
