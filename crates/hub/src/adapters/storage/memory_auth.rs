//! `InMemoryAuthRepository` — users, sessions, keys and RBAC in memory.
//!
//! Seeded like migration `0002_auth.sql`: the permission catalogue and an
//! `admin` role holding all of it. Used by tests and DB-free wiring.

use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use parking_lot::Mutex;

use crate::application::auth::{AuthRepository, CATALOGUE, RbacRepository};
use crate::application::errors::ProxyError;
use crate::domain::auth::{ApiKeyRecord, Role, SessionRecord, SubjectRef, UserRecord};

struct StoredRole {
    id: i64,
    name: String,
    permissions: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    next_id: i64,
    users: Vec<UserRecord>,
    sessions: Vec<(SessionRecord, String)>,
    keys: Vec<(ApiKeyRecord, String)>,
    roles: Vec<StoredRole>,
    subject_roles: HashMap<SubjectRef, BTreeSet<i64>>,
    subject_permissions: HashMap<SubjectRef, BTreeSet<String>>,
}

impl State {
    fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }
}

pub struct InMemoryAuthRepository {
    state: Mutex<State>,
}

impl Default for InMemoryAuthRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryAuthRepository {
    pub fn new() -> Self {
        let mut state = State::default();
        let id = state.id();
        state.roles.push(StoredRole {
            id,
            name: "admin".into(),
            permissions: CATALOGUE.iter().map(|s| s.to_string()).collect(),
        });
        Self {
            state: Mutex::new(state),
        }
    }
}

#[async_trait]
impl AuthRepository for InMemoryAuthRepository {
    async fn count_users(&self) -> Result<u64, ProxyError> {
        Ok(self.state.lock().users.len() as u64)
    }

    async fn create_user(&self, username: &str, password_hash: &str) -> Result<i64, ProxyError> {
        let mut s = self.state.lock();
        if s.users.iter().any(|u| u.username == username) {
            return Err(ProxyError::Conflict(format!(
                "user '{username}' already exists"
            )));
        }
        let id = s.id();
        s.users.push(UserRecord {
            id,
            username: username.into(),
            password_hash: password_hash.into(),
            is_active: true,
            created_at_ms: 0,
            last_login_at_ms: None,
        });
        Ok(id)
    }

    async fn user_by_username(&self, username: &str) -> Result<Option<UserRecord>, ProxyError> {
        let s = self.state.lock();
        Ok(s.users.iter().find(|u| u.username == username).cloned())
    }

    async fn user_by_id(&self, id: i64) -> Result<Option<UserRecord>, ProxyError> {
        Ok(self.state.lock().users.iter().find(|u| u.id == id).cloned())
    }

    async fn list_users(&self) -> Result<Vec<UserRecord>, ProxyError> {
        Ok(self.state.lock().users.clone())
    }

    async fn update_user(
        &self,
        id: i64,
        is_active: Option<bool>,
        password_hash: Option<String>,
    ) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if let Some(u) = s.users.iter_mut().find(|u| u.id == id) {
            if let Some(a) = is_active {
                u.is_active = a;
            }
            if let Some(h) = password_hash {
                u.password_hash = h;
            }
        }
        Ok(())
    }

    async fn touch_login(&self, id: i64, now_ms: i64) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if let Some(u) = s.users.iter_mut().find(|u| u.id == id) {
            u.last_login_at_ms = Some(now_ms);
        }
        Ok(())
    }

    async fn create_session(
        &self,
        user_id: i64,
        token_hash: &str,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<i64, ProxyError> {
        let mut s = self.state.lock();
        let id = s.id();
        s.sessions.push((
            SessionRecord {
                id,
                user_id,
                expires_at_ms,
                last_seen_at_ms: now_ms,
            },
            token_hash.into(),
        ));
        Ok(id)
    }

    async fn session_by_hash(&self, token_hash: &str) -> Result<Option<SessionRecord>, ProxyError> {
        let s = self.state.lock();
        Ok(s.sessions
            .iter()
            .find(|(_, h)| h == token_hash)
            .map(|(r, _)| r.clone()))
    }

    async fn extend_session(
        &self,
        id: i64,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if let Some((r, _)) = s.sessions.iter_mut().find(|(r, _)| r.id == id) {
            r.last_seen_at_ms = now_ms;
            r.expires_at_ms = expires_at_ms;
        }
        Ok(())
    }

    async fn delete_session(&self, token_hash: &str) -> Result<(), ProxyError> {
        self.state.lock().sessions.retain(|(_, h)| h != token_hash);
        Ok(())
    }

    async fn delete_user_sessions(&self, user_id: i64) -> Result<(), ProxyError> {
        self.state
            .lock()
            .sessions
            .retain(|(r, _)| r.user_id != user_id);
        Ok(())
    }

    async fn create_api_key(
        &self,
        user_id: i64,
        name: &str,
        prefix: &str,
        key_hash: &str,
        now_ms: i64,
        expires_at_ms: Option<i64>,
    ) -> Result<i64, ProxyError> {
        let mut s = self.state.lock();
        let id = s.id();
        s.keys.push((
            ApiKeyRecord {
                id,
                user_id,
                name: name.into(),
                prefix: prefix.into(),
                created_at_ms: now_ms,
                last_used_at_ms: None,
                expires_at_ms,
                revoked_at_ms: None,
            },
            key_hash.into(),
        ));
        Ok(id)
    }

    async fn api_key_by_hash(&self, key_hash: &str) -> Result<Option<ApiKeyRecord>, ProxyError> {
        let s = self.state.lock();
        Ok(s.keys
            .iter()
            .find(|(_, h)| h == key_hash)
            .map(|(r, _)| r.clone()))
    }

    async fn list_api_keys(&self, user_id: Option<i64>) -> Result<Vec<ApiKeyRecord>, ProxyError> {
        let s = self.state.lock();
        Ok(s.keys
            .iter()
            .map(|(r, _)| r)
            .filter(|r| user_id.is_none_or(|u| r.user_id == u))
            .cloned()
            .collect())
    }

    async fn revoke_api_key(
        &self,
        id: i64,
        user_id: Option<i64>,
        now_ms: i64,
    ) -> Result<bool, ProxyError> {
        let mut s = self.state.lock();
        let Some((r, _)) = s.keys.iter_mut().find(|(r, _)| {
            r.id == id && r.revoked_at_ms.is_none() && user_id.is_none_or(|u| r.user_id == u)
        }) else {
            return Ok(false);
        };
        r.revoked_at_ms = Some(now_ms);
        Ok(true)
    }

    async fn touch_api_key(&self, id: i64, now_ms: i64) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if let Some((r, _)) = s.keys.iter_mut().find(|(r, _)| r.id == id) {
            r.last_used_at_ms = Some(now_ms);
        }
        Ok(())
    }
}

#[async_trait]
impl RbacRepository for InMemoryAuthRepository {
    async fn permissions_of(&self, subject: SubjectRef) -> Result<Vec<String>, ProxyError> {
        let s = self.state.lock();
        let mut out: BTreeSet<String> = s
            .subject_permissions
            .get(&subject)
            .cloned()
            .unwrap_or_default();
        if let Some(role_ids) = s.subject_roles.get(&subject) {
            for role in s.roles.iter().filter(|r| role_ids.contains(&r.id)) {
                out.extend(role.permissions.iter().cloned());
            }
        }
        Ok(out.into_iter().collect())
    }

    async fn direct_of(
        &self,
        subject: SubjectRef,
    ) -> Result<(Vec<String>, Vec<String>), ProxyError> {
        let s = self.state.lock();
        let mut roles: Vec<String> = s
            .subject_roles
            .get(&subject)
            .map(|ids| {
                s.roles
                    .iter()
                    .filter(|r| ids.contains(&r.id))
                    .map(|r| r.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        roles.sort();
        let permissions = s
            .subject_permissions
            .get(&subject)
            .map(|p| p.iter().cloned().collect())
            .unwrap_or_default();
        Ok((roles, permissions))
    }

    async fn list_roles(&self) -> Result<Vec<Role>, ProxyError> {
        let s = self.state.lock();
        Ok(s.roles
            .iter()
            .map(|r| Role {
                id: r.id,
                name: r.name.clone(),
                permissions: r.permissions.iter().cloned().collect(),
            })
            .collect())
    }

    async fn create_role(&self, name: &str, permissions: &[String]) -> Result<i64, ProxyError> {
        let mut s = self.state.lock();
        if s.roles.iter().any(|r| r.name == name) {
            return Err(ProxyError::Conflict(format!(
                "role '{name}' already exists"
            )));
        }
        let id = s.id();
        s.roles.push(StoredRole {
            id,
            name: name.into(),
            permissions: permissions.iter().cloned().collect(),
        });
        Ok(id)
    }

    async fn set_role_permissions(
        &self,
        role_id: i64,
        permissions: &[String],
    ) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if let Some(r) = s.roles.iter_mut().find(|r| r.id == role_id) {
            r.permissions = permissions.iter().cloned().collect();
        }
        Ok(())
    }

    async fn delete_role(&self, role_id: i64) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        if s.roles.iter().any(|r| r.id == role_id && r.name == "admin") {
            return Err(ProxyError::Conflict(
                "the admin role cannot be deleted".into(),
            ));
        }
        s.roles.retain(|r| r.id != role_id);
        for ids in s.subject_roles.values_mut() {
            ids.remove(&role_id);
        }
        Ok(())
    }

    async fn assign(
        &self,
        subject: SubjectRef,
        roles: &[String],
        permissions: &[String],
    ) -> Result<(), ProxyError> {
        let mut s = self.state.lock();
        let mut role_ids = BTreeSet::new();
        for name in roles {
            let Some(r) = s.roles.iter().find(|r| &r.name == name) else {
                return Err(ProxyError::BadRequest(format!("unknown role '{name}'")));
            };
            role_ids.insert(r.id);
        }
        s.subject_roles.insert(subject, role_ids);
        s.subject_permissions
            .insert(subject, permissions.iter().cloned().collect());
        Ok(())
    }
}

/// Behaviour every auth repository must have; run against each adapter.
#[cfg(any(test, feature = "pg-tests"))]
pub mod contract {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    pub async fn repo_contract(a: &dyn AuthRepository, r: &dyn RbacRepository) {
        // users
        assert_eq!(a.count_users().await.unwrap(), 0);
        let alice = a.create_user("alice", "h1").await.unwrap();
        assert!(matches!(
            a.create_user("alice", "h2").await,
            Err(ProxyError::Conflict(_))
        ));
        let bob = a.create_user("bob", "h2").await.unwrap();
        assert_eq!(a.count_users().await.unwrap(), 2);
        let u = a.user_by_username("alice").await.unwrap().unwrap();
        assert_eq!(
            (u.id, u.is_active, u.password_hash.as_str()),
            (alice, true, "h1")
        );
        assert!(a.user_by_username("carol").await.unwrap().is_none());
        a.update_user(alice, Some(false), Some("h3".into()))
            .await
            .unwrap();
        a.touch_login(alice, 5_000).await.unwrap();
        let u = a.user_by_id(alice).await.unwrap().unwrap();
        assert_eq!((u.is_active, u.password_hash.as_str()), (false, "h3"));
        assert_eq!(u.last_login_at_ms, Some(5_000));
        let names: Vec<_> = a
            .list_users()
            .await
            .unwrap()
            .into_iter()
            .map(|u| u.username)
            .collect();
        assert_eq!(names, s(&["alice", "bob"]));

        // sessions
        let sid = a.create_session(alice, "t1", 1_000, 2_000).await.unwrap();
        let got = a.session_by_hash("t1").await.unwrap().unwrap();
        assert_eq!(
            got,
            SessionRecord {
                id: sid,
                user_id: alice,
                expires_at_ms: 2_000,
                last_seen_at_ms: 1_000
            }
        );
        a.extend_session(sid, 1_500, 9_000).await.unwrap();
        let got = a.session_by_hash("t1").await.unwrap().unwrap();
        assert_eq!((got.expires_at_ms, got.last_seen_at_ms), (9_000, 1_500));
        a.delete_session("t1").await.unwrap();
        assert!(a.session_by_hash("t1").await.unwrap().is_none());
        a.create_session(alice, "t2", 1_000, 2_000).await.unwrap();
        a.create_session(bob, "t3", 1_000, 2_000).await.unwrap();
        a.delete_user_sessions(alice).await.unwrap();
        assert!(a.session_by_hash("t2").await.unwrap().is_none());
        assert!(a.session_by_hash("t3").await.unwrap().is_some());

        // keys
        let k = a
            .create_api_key(alice, "ci", "abcd1234", "kh1", 1_000, Some(10_000))
            .await
            .unwrap();
        let got = a.api_key_by_hash("kh1").await.unwrap().unwrap();
        assert_eq!(
            got,
            ApiKeyRecord {
                id: k,
                user_id: alice,
                name: "ci".into(),
                prefix: "abcd1234".into(),
                created_at_ms: 1_000,
                last_used_at_ms: None,
                expires_at_ms: Some(10_000),
                revoked_at_ms: None,
            }
        );
        let k2 = a
            .create_api_key(bob, "laptop", "wxyz9876", "kh2", 1_000, None)
            .await
            .unwrap();
        assert_eq!(a.list_api_keys(Some(alice)).await.unwrap().len(), 1);
        assert_eq!(a.list_api_keys(None).await.unwrap().len(), 2);
        assert!(!a.revoke_api_key(k, Some(bob), 2_000).await.unwrap());
        assert!(a.revoke_api_key(k, Some(alice), 2_000).await.unwrap());
        assert!(!a.revoke_api_key(k, None, 3_000).await.unwrap());
        let got = a.api_key_by_hash("kh1").await.unwrap().unwrap();
        assert_eq!(got.revoked_at_ms, Some(2_000));
        a.touch_api_key(k2, 4_000).await.unwrap();
        let got = a.api_key_by_hash("kh2").await.unwrap().unwrap();
        assert_eq!(got.last_used_at_ms, Some(4_000));

        // rbac
        let roles = r.list_roles().await.unwrap();
        let admin = roles.iter().find(|x| x.name == "admin").expect("admin");
        assert_eq!(admin.permissions.len(), CATALOGUE.len());
        let reader = r.create_role("reader", &s(&["usage.read"])).await.unwrap();
        assert!(matches!(
            r.create_role("reader", &[]).await,
            Err(ProxyError::Conflict(_))
        ));
        let alice_s = SubjectRef::user(alice);
        r.assign(alice_s, &s(&["reader"]), &s(&["llm.invoke:glm-*"]))
            .await
            .unwrap();
        assert_eq!(
            r.permissions_of(alice_s).await.unwrap(),
            s(&["llm.invoke:glm-*", "usage.read"])
        );
        assert_eq!(
            r.direct_of(alice_s).await.unwrap(),
            (s(&["reader"]), s(&["llm.invoke:glm-*"]))
        );
        r.assign(SubjectRef::api_key(k2), &[], &s(&["llm.invoke:*"]))
            .await
            .unwrap();
        assert!(
            r.permissions_of(SubjectRef::user(bob))
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            r.permissions_of(SubjectRef::api_key(k2)).await.unwrap(),
            s(&["llm.invoke:*"])
        );
        r.set_role_permissions(reader, &s(&["usage.read", "usage.read_all"]))
            .await
            .unwrap();
        assert!(
            r.permissions_of(alice_s)
                .await
                .unwrap()
                .contains(&"usage.read_all".to_string())
        );
        r.assign(alice_s, &[], &s(&["keys.manage"])).await.unwrap();
        assert_eq!(
            r.permissions_of(alice_s).await.unwrap(),
            s(&["keys.manage"])
        );
        assert!(matches!(
            r.assign(alice_s, &s(&["nope"]), &[]).await,
            Err(ProxyError::BadRequest(_))
        ));
        assert!(matches!(
            r.delete_role(admin.id).await,
            Err(ProxyError::Conflict(_))
        ));
        r.assign(alice_s, &s(&["reader"]), &[]).await.unwrap();
        r.delete_role(reader).await.unwrap();
        assert!(
            r.list_roles()
                .await
                .unwrap()
                .iter()
                .all(|x| x.name != "reader")
        );
        assert!(r.permissions_of(alice_s).await.unwrap().is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn in_memory_repository_meets_the_contract() {
        let repo = InMemoryAuthRepository::new();
        contract::repo_contract(&repo, &repo).await;
    }
}
