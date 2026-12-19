//! `AuthService` — logins, sessions and API-key authentication.
//!
//! Resolved principals are cached by token digest for a short time; every
//! write to users, keys or roles calls `invalidate`, so a revoke or a
//! deactivation applies to the very next request.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use parking_lot::Mutex;
use shared::application::ports::Clock;

use crate::application::auth::{
    AuthRepository, Authenticator, PasswordHasher, PermissionSet, Principal, RbacRepository,
    TokenService,
};
use crate::application::errors::ProxyError;
use crate::domain::auth::{SubjectRef, UserRecord};

const API_KEY_PREFIX: &str = "sk-hub-";
pub const SESSION_TTL_MS: i64 = 30 * 86_400_000;
const SESSION_SLIDE_EVERY_MS: i64 = 3_600_000;
const CACHE_TTL_MS: i64 = 30_000;
const KEY_TOUCH_EVERY_MS: i64 = 60_000;
const BAD_LOGIN: &str = "wrong username or password";

#[derive(Clone)]
struct CacheEntry {
    principal: Principal,
    cached_at_ms: i64,
    expires_at_ms: Option<i64>,
}

pub struct AuthService {
    auth: Arc<dyn AuthRepository>,
    rbac: Arc<dyn RbacRepository>,
    hasher: Arc<dyn PasswordHasher>,
    tokens: Arc<dyn TokenService>,
    clock: Arc<dyn Clock>,
    cache: Mutex<HashMap<String, CacheEntry>>,
    key_touched: Mutex<HashMap<i64, i64>>,
    dummy_hash: OnceLock<String>,
}

impl AuthService {
    pub fn new(
        auth: Arc<dyn AuthRepository>,
        rbac: Arc<dyn RbacRepository>,
        hasher: Arc<dyn PasswordHasher>,
        tokens: Arc<dyn TokenService>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            auth,
            rbac,
            hasher,
            tokens,
            clock,
            cache: Mutex::new(HashMap::new()),
            key_touched: Mutex::new(HashMap::new()),
            dummy_hash: OnceLock::new(),
        }
    }

    /// Drops every cached principal. Called by each auth write.
    pub fn invalidate(&self) {
        self.cache.lock().clear();
    }

    pub fn digest(&self, token: &str) -> String {
        self.tokens.digest(token)
    }

    /// Checks the password and opens a session. Unknown users, inactive
    /// users and wrong passwords all fail with the same message.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(String, Principal), ProxyError> {
        let user = self.auth.user_by_username(username).await?;
        let Some(user) = user.filter(|u| u.is_active) else {
            // Spend the same work as a real check so timing does not tell.
            let dummy = self
                .dummy_hash
                .get_or_init(|| self.hasher.hash("dummy-password").unwrap_or_default());
            let _ = self.hasher.verify(password, dummy);
            return Err(ProxyError::Unauthorized(BAD_LOGIN.into()));
        };
        if !self.hasher.verify(password, &user.password_hash) {
            return Err(ProxyError::Unauthorized(BAD_LOGIN.into()));
        }
        let now = self.clock.now_ms();
        let token = self.tokens.new_session_token();
        self.auth
            .create_session(user.id, &self.digest(&token), now, now + SESSION_TTL_MS)
            .await?;
        self.auth.touch_login(user.id, now).await?;
        let principal = self.principal(&user, None).await?;
        Ok((token, principal))
    }

    pub async fn logout(&self, token: &str) -> Result<(), ProxyError> {
        self.auth.delete_session(&self.digest(token)).await?;
        self.invalidate();
        Ok(())
    }

    async fn principal(
        &self,
        user: &UserRecord,
        api_key_id: Option<i64>,
    ) -> Result<Principal, ProxyError> {
        let subject = match api_key_id {
            Some(id) => SubjectRef::api_key(id),
            None => SubjectRef::user(user.id),
        };
        let mut names = self.rbac.permissions_of(subject).await?;
        if api_key_id.is_some() {
            // A key never holds more than its owner holds today.
            let owner = PermissionSet::from_names(
                self.rbac.permissions_of(SubjectRef::user(user.id)).await?,
            );
            names.retain(|n| owner.covers(n));
        }
        Ok(Principal {
            user_id: user.id,
            username: user.username.clone(),
            api_key_id,
            permissions: PermissionSet::from_names(names),
        })
    }

    fn cached(&self, digest: &str, now: i64) -> Option<Principal> {
        let cache = self.cache.lock();
        let e = cache.get(digest)?;
        let fresh = now - e.cached_at_ms < CACHE_TTL_MS;
        let alive = e.expires_at_ms.is_none_or(|t| t > now);
        (fresh && alive).then(|| e.principal.clone())
    }

    fn remember(&self, digest: String, principal: &Principal, now: i64, expires: Option<i64>) {
        self.cache.lock().insert(
            digest,
            CacheEntry {
                principal: principal.clone(),
                cached_at_ms: now,
                expires_at_ms: expires,
            },
        );
    }

    async fn active_user(&self, id: i64, what: &str) -> Result<UserRecord, ProxyError> {
        match self.auth.user_by_id(id).await? {
            Some(u) if u.is_active => Ok(u),
            _ => Err(ProxyError::Unauthorized(format!(
                "{what} owner is inactive"
            ))),
        }
    }

    async fn touch_key(&self, id: i64, now: i64) -> Result<(), ProxyError> {
        let due = {
            let mut touched = self.key_touched.lock();
            let due = touched
                .get(&id)
                .is_none_or(|t| now - t >= KEY_TOUCH_EVERY_MS);
            if due {
                touched.insert(id, now);
            }
            due
        };
        if due {
            self.auth.touch_api_key(id, now).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl Authenticator for AuthService {
    async fn by_api_key(&self, raw: Option<&str>) -> Result<Principal, ProxyError> {
        let raw = raw
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .ok_or_else(|| ProxyError::Unauthorized("missing API key".into()))?;
        if !raw.starts_with(API_KEY_PREFIX) {
            return Err(ProxyError::Unauthorized(
                "invalid API key: use a key created in llm-hub".into(),
            ));
        }
        let now = self.clock.now_ms();
        // Keys and sessions are cached apart so neither passes for the other.
        let digest = format!("key:{}", self.digest(raw));
        if let Some(p) = self.cached(&digest, now) {
            if let Some(id) = p.api_key_id {
                self.touch_key(id, now).await?;
            }
            return Ok(p);
        }
        let key = self
            .auth
            .api_key_by_hash(&self.digest(raw))
            .await?
            .ok_or_else(|| ProxyError::Unauthorized("invalid API key".into()))?;
        if key.revoked_at_ms.is_some() {
            return Err(ProxyError::Unauthorized("API key revoked".into()));
        }
        if key.expires_at_ms.is_some_and(|t| t <= now) {
            return Err(ProxyError::Unauthorized("API key expired".into()));
        }
        let user = self.active_user(key.user_id, "API key").await?;
        let principal = self.principal(&user, Some(key.id)).await?;
        self.remember(digest, &principal, now, key.expires_at_ms);
        self.touch_key(key.id, now).await?;
        Ok(principal)
    }

    async fn by_session(&self, token: Option<&str>) -> Result<Principal, ProxyError> {
        let token = token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| ProxyError::Unauthorized("not signed in".into()))?;
        let now = self.clock.now_ms();
        let digest = format!("session:{}", self.digest(token));
        if let Some(p) = self.cached(&digest, now) {
            return Ok(p);
        }
        let session = self
            .auth
            .session_by_hash(&self.digest(token))
            .await?
            .filter(|s| s.expires_at_ms > now)
            .ok_or_else(|| ProxyError::Unauthorized("session expired".into()))?;
        let user = self.active_user(session.user_id, "session").await?;
        let mut expires = session.expires_at_ms;
        if now - session.last_seen_at_ms >= SESSION_SLIDE_EVERY_MS {
            expires = now + SESSION_TTL_MS;
            self.auth.extend_session(session.id, now, expires).await?;
        }
        let principal = self.principal(&user, None).await?;
        self.remember(digest, &principal, now, Some(expires));
        Ok(principal)
    }
}
