//! Ports of the auth module: storage, password hashing and token minting.

use async_trait::async_trait;

use crate::application::auth::PermissionSet;
use crate::application::errors::ProxyError;
use crate::domain::auth::{ApiKeyRecord, Role, SessionRecord, SubjectRef, UserRecord};

/// An authenticated caller: a user, and the key they called with if any.
/// `permissions` are the key's own for key calls, the user's otherwise.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user_id: i64,
    pub username: String,
    pub api_key_id: Option<i64>,
    pub permissions: PermissionSet,
}

/// Turns a raw credential into a `Principal`, or `Unauthorized`.
#[async_trait]
pub trait Authenticator: Send + Sync {
    /// A virtual key (`sk-hub-…`) from `x-api-key` or a bearer header.
    async fn by_api_key(&self, raw: Option<&str>) -> Result<Principal, ProxyError>;
    /// A login session token from the cookie or a bearer header.
    async fn by_session(&self, token: Option<&str>) -> Result<Principal, ProxyError>;
}

/// Users, sessions and API keys.
#[async_trait]
pub trait AuthRepository: Send + Sync {
    async fn count_users(&self) -> Result<u64, ProxyError>;
    /// Fails with `Conflict` when the username is taken.
    async fn create_user(&self, username: &str, password_hash: &str) -> Result<i64, ProxyError>;
    async fn user_by_username(&self, username: &str) -> Result<Option<UserRecord>, ProxyError>;
    async fn user_by_id(&self, id: i64) -> Result<Option<UserRecord>, ProxyError>;
    async fn list_users(&self) -> Result<Vec<UserRecord>, ProxyError>;
    async fn update_user(
        &self,
        id: i64,
        is_active: Option<bool>,
        password_hash: Option<String>,
    ) -> Result<(), ProxyError>;
    async fn touch_login(&self, id: i64, now_ms: i64) -> Result<(), ProxyError>;

    async fn create_session(
        &self,
        user_id: i64,
        token_hash: &str,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<i64, ProxyError>;
    async fn session_by_hash(&self, token_hash: &str) -> Result<Option<SessionRecord>, ProxyError>;
    async fn extend_session(
        &self,
        id: i64,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<(), ProxyError>;
    async fn delete_session(&self, token_hash: &str) -> Result<(), ProxyError>;
    async fn delete_user_sessions(&self, user_id: i64) -> Result<(), ProxyError>;

    async fn create_api_key(
        &self,
        user_id: i64,
        name: &str,
        prefix: &str,
        key_hash: &str,
        now_ms: i64,
        expires_at_ms: Option<i64>,
    ) -> Result<i64, ProxyError>;
    async fn api_key_by_hash(&self, key_hash: &str) -> Result<Option<ApiKeyRecord>, ProxyError>;
    /// `Some(user_id)` lists that user's keys only.
    async fn list_api_keys(&self, user_id: Option<i64>) -> Result<Vec<ApiKeyRecord>, ProxyError>;
    /// `Some(user_id)` revokes only a key of that owner. Returns whether a
    /// live key was revoked.
    async fn revoke_api_key(
        &self,
        id: i64,
        user_id: Option<i64>,
        now_ms: i64,
    ) -> Result<bool, ProxyError>;
    async fn touch_api_key(&self, id: i64, now_ms: i64) -> Result<(), ProxyError>;
}

/// Roles, permissions and their assignment to users and keys.
#[async_trait]
pub trait RbacRepository: Send + Sync {
    /// Direct permissions ∪ permissions of the subject's roles.
    async fn permissions_of(&self, subject: SubjectRef) -> Result<Vec<String>, ProxyError>;
    /// The subject's direct `(roles, permissions)`, each sorted.
    async fn direct_of(
        &self,
        subject: SubjectRef,
    ) -> Result<(Vec<String>, Vec<String>), ProxyError>;
    async fn list_roles(&self) -> Result<Vec<Role>, ProxyError>;
    /// Fails with `Conflict` when the name is taken.
    async fn create_role(&self, name: &str, permissions: &[String]) -> Result<i64, ProxyError>;
    async fn set_role_permissions(
        &self,
        role_id: i64,
        permissions: &[String],
    ) -> Result<(), ProxyError>;
    /// Refuses the `admin` role with `Conflict`.
    async fn delete_role(&self, role_id: i64) -> Result<(), ProxyError>;
    /// Replaces the subject's direct roles and permissions. An unknown role
    /// is `BadRequest`; permission rows are created on demand.
    async fn assign(
        &self,
        subject: SubjectRef,
        roles: &[String],
        permissions: &[String],
    ) -> Result<(), ProxyError>;
}

pub trait PasswordHasher: Send + Sync {
    fn hash(&self, password: &str) -> Result<String, ProxyError>;
    fn verify(&self, password: &str, hash: &str) -> bool;
}

pub trait TokenService: Send + Sync {
    /// `sk-hub-` followed by 32 random bytes in base62.
    fn new_api_key(&self) -> String;
    /// 32 random bytes in base62.
    fn new_session_token(&self) -> String;
    /// SHA-256 of the token, lowercase hex.
    fn digest(&self, token: &str) -> String;
}
