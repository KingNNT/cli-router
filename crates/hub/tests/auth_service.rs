//! AuthService and the auth use cases over the in-memory repository.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::NaiveDate;
use hub::adapters::auth::RandomTokens;
use hub::adapters::storage::memory_auth::InMemoryAuthRepository;
use hub::application::ProxyError;
use hub::application::auth::{
    AuthRepository, AuthService, Authenticator, BootstrapAdmin, CreateApiKey, ManageRoles,
    ManageUsers, NewKey, NewUser, PasswordHasher, Principal, RevokeApiKey, TokenService,
    UserUpdate,
};
use shared::application::ports::Clock;

const DAY: i64 = 86_400_000;

struct TestClock(AtomicI64);

impl TestClock {
    fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn today(&self) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 19).unwrap()
    }
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Cheap stand-in for argon2 so the suite stays fast.
struct PlainHasher;

impl PasswordHasher for PlainHasher {
    fn hash(&self, password: &str) -> Result<String, ProxyError> {
        Ok(format!("plain:{password}"))
    }
    fn verify(&self, password: &str, hash: &str) -> bool {
        hash == format!("plain:{password}")
    }
}

struct Hub {
    repo: Arc<InMemoryAuthRepository>,
    clock: Arc<TestClock>,
    service: Arc<AuthService>,
    users: ManageUsers,
    roles: ManageRoles,
    create_key: CreateApiKey,
    revoke_key: RevokeApiKey,
}

fn hub() -> Hub {
    let repo = Arc::new(InMemoryAuthRepository::new());
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000_000_000)));
    let service = Arc::new(AuthService::new(
        repo.clone(),
        repo.clone(),
        Arc::new(PlainHasher),
        Arc::new(RandomTokens),
        clock.clone(),
    ));
    Hub {
        users: ManageUsers::new(
            service.clone(),
            repo.clone(),
            repo.clone(),
            Arc::new(PlainHasher),
        ),
        roles: ManageRoles::new(service.clone(), repo.clone()),
        create_key: CreateApiKey::new(
            service.clone(),
            repo.clone(),
            repo.clone(),
            Arc::new(RandomTokens),
            clock.clone(),
        ),
        revoke_key: RevokeApiKey::new(service.clone(), repo.clone(), clock.clone()),
        repo,
        clock,
        service,
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

impl Hub {
    async fn user(&self, name: &str, roles: &[&str], permissions: &[&str]) -> Principal {
        self.users
            .create(NewUser {
                username: name.into(),
                password: "correct horse".into(),
                roles: s(roles),
                permissions: s(permissions),
            })
            .await
            .unwrap();
        self.service.login(name, "correct horse").await.unwrap().1
    }

    async fn key(&self, owner: &Principal, permissions: &[&str]) -> String {
        self.create_key
            .execute(
                owner,
                NewKey {
                    name: "k".into(),
                    expires_at_ms: None,
                    roles: vec![],
                    permissions: s(permissions),
                },
            )
            .await
            .unwrap()
            .0
    }
}

fn unauthorized<T: std::fmt::Debug>(r: Result<T, ProxyError>) -> String {
    match r {
        Err(ProxyError::Unauthorized(m)) => m,
        other => panic!("expected Unauthorized, got {other:?}"),
    }
}

#[tokio::test]
async fn login_then_session_authenticates() {
    let h = hub();
    h.user("alice", &[], &["usage.read"]).await;
    let (token, p) = h.service.login("alice", "correct horse").await.unwrap();
    assert_eq!(p.username, "alice");
    let again = h.service.by_session(Some(&token)).await.unwrap();
    assert_eq!(again.user_id, p.user_id);
    assert_eq!(again.api_key_id, None);
    assert!(again.permissions.has("usage.read"));
    unauthorized(h.service.by_session(None).await);
    unauthorized(h.service.by_session(Some("nope")).await);
    h.service.logout(&token).await.unwrap();
    unauthorized(h.service.by_session(Some(&token)).await);
}

#[tokio::test]
async fn wrong_password_and_unknown_user_give_same_error() {
    let h = hub();
    h.user("alice", &[], &[]).await;
    let wrong = unauthorized(h.service.login("alice", "wrong").await);
    let unknown = unauthorized(h.service.login("mallory", "wrong").await);
    assert_eq!(wrong, unknown);
}

#[tokio::test]
async fn inactive_user_cannot_log_in() {
    let h = hub();
    let admin = h.user("root", &["admin"], &[]).await;
    let alice = h.user("alice", &[], &[]).await;
    h.users
        .update(
            &admin,
            alice.user_id,
            UserUpdate {
                is_active: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    unauthorized(h.service.login("alice", "correct horse").await);
}

#[tokio::test]
async fn expired_session_is_rejected() {
    let h = hub();
    h.user("alice", &[], &[]).await;
    let (token, _) = h.service.login("alice", "correct horse").await.unwrap();
    h.clock.advance(31 * DAY);
    unauthorized(h.service.by_session(Some(&token)).await);
}

#[tokio::test]
async fn session_expiry_slides() {
    let h = hub();
    h.user("alice", &[], &[]).await;
    let (token, _) = h.service.login("alice", "correct horse").await.unwrap();
    for _ in 0..3 {
        h.clock.advance(20 * DAY);
        h.service.by_session(Some(&token)).await.unwrap();
    }
    let digest = RandomTokens.digest(&token);
    let session = h.repo.session_by_hash(&digest).await.unwrap().unwrap();
    assert_eq!(session.expires_at_ms, h.clock.now_ms() + 30 * DAY);
}

#[tokio::test]
async fn revoked_key_is_rejected_immediately() {
    let h = hub();
    let alice = h.user("alice", &[], &["llm.invoke:*"]).await;
    let (key, view) = h
        .create_key
        .execute(
            &alice,
            NewKey {
                name: "ci".into(),
                expires_at_ms: None,
                roles: vec![],
                permissions: s(&["llm.invoke:*"]),
            },
        )
        .await
        .unwrap();
    let p = h.service.by_api_key(Some(&key)).await.unwrap();
    assert_eq!(p.api_key_id, Some(view.record.id));
    h.revoke_key.execute(&alice, view.record.id).await.unwrap();
    unauthorized(h.service.by_api_key(Some(&key)).await);
}

#[tokio::test]
async fn revoking_another_users_key_is_not_found() {
    let h = hub();
    let alice = h.user("alice", &[], &["llm.invoke:*"]).await;
    let bob = h.user("bob", &[], &[]).await;
    let key = h.key(&alice, &["llm.invoke:*"]).await;
    let id = h
        .service
        .by_api_key(Some(&key))
        .await
        .unwrap()
        .api_key_id
        .unwrap();
    assert!(matches!(
        h.revoke_key.execute(&bob, id).await,
        Err(ProxyError::NotFound(_))
    ));
    h.service.by_api_key(Some(&key)).await.unwrap();
}

#[tokio::test]
async fn deactivated_owner_rejects_key() {
    let h = hub();
    let admin = h.user("root", &["admin"], &[]).await;
    let alice = h.user("alice", &[], &["llm.invoke:*"]).await;
    let key = h.key(&alice, &["llm.invoke:*"]).await;
    h.service.by_api_key(Some(&key)).await.unwrap();
    h.users
        .update(
            &admin,
            alice.user_id,
            UserUpdate {
                is_active: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    unauthorized(h.service.by_api_key(Some(&key)).await);
}

#[tokio::test]
async fn expired_key_is_rejected() {
    let h = hub();
    let alice = h.user("alice", &[], &["llm.invoke:*"]).await;
    let (key, _) = h
        .create_key
        .execute(
            &alice,
            NewKey {
                name: "short".into(),
                expires_at_ms: Some(h.clock.now_ms() + 60_000),
                roles: vec![],
                permissions: s(&["llm.invoke:*"]),
            },
        )
        .await
        .unwrap();
    h.service.by_api_key(Some(&key)).await.unwrap();
    h.clock.advance(61_000);
    unauthorized(h.service.by_api_key(Some(&key)).await);
}

#[tokio::test]
async fn key_permissions_are_its_own_not_the_owners() {
    let h = hub();
    let alice = h.user("alice", &[], &["llm.invoke:*", "usage.read"]).await;
    let key = h.key(&alice, &["llm.invoke:glm-*"]).await;
    let p = h.service.by_api_key(Some(&key)).await.unwrap();
    assert!(p.permissions.may_invoke("glm-4.7"));
    assert!(!p.permissions.may_invoke("claude-x"));
    assert!(!p.permissions.has("usage.read"));
}

#[tokio::test]
async fn key_cannot_exceed_owner() {
    let h = hub();
    let alice = h.user("alice", &[], &["llm.invoke:glm-*"]).await;
    let ask = |roles: &[&str], permissions: &[&str]| NewKey {
        name: "k".into(),
        expires_at_ms: None,
        roles: s(roles),
        permissions: s(permissions),
    };
    for (roles, permissions) in [
        (&[][..], &["llm.invoke:*"][..]),
        (&[], &["llm.invoke:glm-4*"]),
        (&["admin"], &[]),
    ] {
        let r = h.create_key.execute(&alice, ask(roles, permissions)).await;
        assert!(
            matches!(r, Err(ProxyError::Forbidden(_))),
            "{roles:?} {permissions:?}: {r:?}"
        );
    }
    let r = h.create_key.execute(&alice, ask(&[], &[])).await;
    assert!(matches!(r, Err(ProxyError::BadRequest(_))), "{r:?}");
    let r = h
        .create_key
        .execute(&alice, ask(&[], &["llm.invoke:["]))
        .await;
    assert!(matches!(r, Err(ProxyError::BadRequest(_))), "{r:?}");
    h.create_key
        .execute(&alice, ask(&[], &["llm.invoke:glm-*"]))
        .await
        .unwrap();
}

#[tokio::test]
async fn api_key_input_is_checked() {
    let h = hub();
    unauthorized(h.service.by_api_key(None).await);
    unauthorized(h.service.by_api_key(Some("sk-hub-unknown")).await);
    unauthorized(h.service.by_api_key(Some("sk-ant-real-provider-key")).await);
}

#[tokio::test]
async fn bootstrap_creates_admin_once() {
    let h = hub();
    let boot = BootstrapAdmin::new(h.repo.clone(), h.repo.clone(), Arc::new(PlainHasher));
    let missing = boot.run(Some("root"), None).await;
    match missing {
        Err(ProxyError::BadRequest(m)) => assert!(m.contains("LLM_HUB_ADMIN_USERNAME"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(
        boot.run(Some("root"), Some("first-password"))
            .await
            .unwrap()
    );
    let (_, p) = h.service.login("root", "first-password").await.unwrap();
    assert!(p.permissions.has("users.manage"));
    assert!(p.permissions.may_invoke("anything"));
    assert!(
        !boot
            .run(Some("root"), Some("other-password"))
            .await
            .unwrap()
    );
    h.service.login("root", "first-password").await.unwrap();
}

#[tokio::test]
async fn admins_cannot_lock_themselves_out() {
    let h = hub();
    let admin = h.user("root", &["admin"], &[]).await;
    let r = h
        .users
        .update(
            &admin,
            admin.user_id,
            UserUpdate {
                is_active: Some(false),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(r, Err(ProxyError::BadRequest(_))), "{r:?}");
    let admin_role = h
        .roles
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.name == "admin")
        .unwrap();
    assert!(matches!(
        h.roles
            .set_permissions(admin_role.id, s(&["usage.read"]))
            .await,
        Err(ProxyError::Conflict(_))
    ));
    assert!(matches!(
        h.roles.delete(admin_role.id).await,
        Err(ProxyError::Conflict(_))
    ));
}

#[tokio::test]
async fn role_changes_apply_without_waiting_for_the_cache() {
    let h = hub();
    let reader = h
        .roles
        .create("reader".into(), s(&["usage.read"]))
        .await
        .unwrap();
    h.user("alice", &["reader"], &[]).await;
    let (token, _) = h.service.login("alice", "correct horse").await.unwrap();
    assert!(
        h.service
            .by_session(Some(&token))
            .await
            .unwrap()
            .permissions
            .has("usage.read")
    );
    h.roles
        .set_permissions(reader, s(&["usage.read_all"]))
        .await
        .unwrap();
    let p = h.service.by_session(Some(&token)).await.unwrap();
    assert!(!p.permissions.has("usage.read"));
    assert!(p.permissions.has("usage.read_all"));
}

#[tokio::test]
async fn user_views_list_roles_and_permissions() {
    let h = hub();
    h.user("alice", &["admin"], &["llm.invoke:glm-*"]).await;
    let users = h.users.list().await.unwrap();
    let alice = users.iter().find(|u| u.username == "alice").unwrap();
    assert_eq!(alice.roles, s(&["admin"]));
    assert_eq!(alice.permissions, s(&["llm.invoke:glm-*"]));
    assert!(alice.is_active);
    let r = h
        .users
        .create(NewUser {
            username: "bob".into(),
            password: "short".into(),
            roles: vec![],
            permissions: vec![],
        })
        .await;
    assert!(matches!(r, Err(ProxyError::BadRequest(_))), "{r:?}");
}

#[tokio::test]
async fn an_api_key_is_never_a_session() {
    let h = hub();
    let admin = h.user("root", &["admin"], &[]).await;
    let key = h.key(&admin, &["users.manage", "llm.invoke:*"]).await;
    h.service.by_api_key(Some(&key)).await.unwrap();
    unauthorized(h.service.by_session(Some(&key)).await);
}

#[tokio::test]
async fn a_key_loses_what_its_owner_loses() {
    let h = hub();
    h.user("root", &["admin"], &[]).await;
    let bob = h.user("bob", &["admin"], &[]).await;
    let key = h.key(&bob, &["users.manage", "llm.invoke:*"]).await;
    let root = h.service.login("root", "correct horse").await.unwrap().1;
    h.users
        .update(
            &root,
            bob.user_id,
            UserUpdate {
                roles: Some(vec![]),
                permissions: Some(s(&["usage.read", "llm.invoke:glm-*"])),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let p = h.service.by_api_key(Some(&key)).await.unwrap();
    assert!(!p.permissions.has("users.manage"));
    assert!(!p.permissions.may_invoke("claude-opus-4"));
}

#[tokio::test]
async fn the_last_user_manager_cannot_be_removed() {
    let h = hub();
    let root = h.user("root", &["admin"], &[]).await;
    let demote = h
        .users
        .update(
            &root,
            root.user_id,
            UserUpdate {
                roles: Some(vec![]),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(demote, Err(ProxyError::Conflict(_))), "{demote:?}");

    let other = h.user("other", &[], &["users.manage"]).await;
    let off = h
        .users
        .update(
            &root,
            other.user_id,
            UserUpdate {
                is_active: Some(false),
                ..Default::default()
            },
        )
        .await;
    assert!(off.is_ok(), "another manager remains: {off:?}");
    // With `other` inactive, root is again the last one.
    let demote = h
        .users
        .update(
            &root,
            root.user_id,
            UserUpdate {
                permissions: Some(vec![]),
                roles: Some(s(&["nope"])),
                ..Default::default()
            },
        )
        .await;
    assert!(demote.is_err());
}

#[tokio::test]
async fn bad_input_writes_nothing() {
    let h = hub();
    let root = h.user("root", &["admin"], &[]).await;
    let bad = h
        .users
        .create(NewUser {
            username: "carol".into(),
            password: "correct horse".into(),
            roles: s(&["nope"]),
            permissions: vec![],
        })
        .await;
    assert!(matches!(bad, Err(ProxyError::BadRequest(_))), "{bad:?}");
    assert!(h.repo.user_by_username("carol").await.unwrap().is_none());

    let bob = h.user("bob", &[], &["usage.read"]).await;
    let bad = h
        .users
        .update(
            &root,
            bob.user_id,
            UserUpdate {
                is_active: Some(false),
                roles: Some(s(&["nope"])),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(bad, Err(ProxyError::BadRequest(_))), "{bad:?}");
    assert!(
        h.repo
            .user_by_id(bob.user_id)
            .await
            .unwrap()
            .unwrap()
            .is_active
    );
}
