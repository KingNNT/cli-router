//! Auth use cases: the first admin, API keys, users and roles.

use std::sync::Arc;

use shared::application::ports::Clock;

use crate::application::auth::{
    AuthRepository, AuthService, PasswordHasher, Principal, RbacRepository, TokenService,
    is_valid_permission,
};
use crate::application::errors::ProxyError;
use crate::domain::auth::{ApiKeyRecord, Role, SubjectRef, UserRecord};

const ADMIN_ROLE: &str = "admin";
const KEY_PREFIX: &str = "sk-hub-";
const PREFIX_LEN: usize = 8;
const MIN_PASSWORD_LEN: usize = 8;

fn check_permissions(names: &[String]) -> Result<(), ProxyError> {
    match names.iter().find(|p| !is_valid_permission(p)) {
        Some(bad) => Err(ProxyError::BadRequest(format!(
            "unknown permission '{bad}'"
        ))),
        None => Ok(()),
    }
}

fn check_password(password: &str) -> Result<(), ProxyError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(ProxyError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

/// Creates the first admin from the environment when there are no users.
pub struct BootstrapAdmin {
    auth: Arc<dyn AuthRepository>,
    rbac: Arc<dyn RbacRepository>,
    hasher: Arc<dyn PasswordHasher>,
}

impl BootstrapAdmin {
    pub fn new(
        auth: Arc<dyn AuthRepository>,
        rbac: Arc<dyn RbacRepository>,
        hasher: Arc<dyn PasswordHasher>,
    ) -> Self {
        Self { auth, rbac, hasher }
    }

    /// `Ok(true)` when it created the admin, `Ok(false)` when users exist.
    pub async fn run(
        &self,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<bool, ProxyError> {
        if self.auth.count_users().await? > 0 {
            return Ok(false);
        }
        let username = username.map(str::trim).filter(|u| !u.is_empty());
        let password = password.filter(|p| !p.is_empty());
        let (Some(username), Some(password)) = (username, password) else {
            return Err(ProxyError::BadRequest(
                "no users: set LLM_HUB_ADMIN_USERNAME and LLM_HUB_ADMIN_PASSWORD".into(),
            ));
        };
        check_password(password)?;
        let id = self
            .auth
            .create_user(username, &self.hasher.hash(password)?)
            .await?;
        self.rbac
            .assign(SubjectRef::user(id), &[ADMIN_ROLE.into()], &[])
            .await?;
        Ok(true)
    }
}

/// A key with its direct roles and permissions.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiKeyView {
    pub record: ApiKeyRecord,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewKey {
    pub name: String,
    pub expires_at_ms: Option<i64>,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

pub struct CreateApiKey {
    service: Arc<AuthService>,
    auth: Arc<dyn AuthRepository>,
    rbac: Arc<dyn RbacRepository>,
    tokens: Arc<dyn TokenService>,
    clock: Arc<dyn Clock>,
}

impl CreateApiKey {
    pub fn new(
        service: Arc<AuthService>,
        auth: Arc<dyn AuthRepository>,
        rbac: Arc<dyn RbacRepository>,
        tokens: Arc<dyn TokenService>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            service,
            auth,
            rbac,
            tokens,
            clock,
        }
    }

    /// Returns the secret (shown once) and the stored key. Every permission
    /// the key gets, directly or through a role, must be covered by the
    /// owner's own permissions.
    pub async fn execute(
        &self,
        owner: &Principal,
        new: NewKey,
    ) -> Result<(String, ApiKeyView), ProxyError> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(ProxyError::BadRequest("a key needs a name".into()));
        }
        if new.roles.is_empty() && new.permissions.is_empty() {
            return Err(ProxyError::BadRequest(
                "a key needs at least one role or permission".into(),
            ));
        }
        check_permissions(&new.permissions)?;
        if let Some(p) = new
            .permissions
            .iter()
            .find(|p| !owner.permissions.covers(p))
        {
            return Err(ProxyError::Forbidden(format!(
                "permission '{p}' is not held by the key owner"
            )));
        }
        let roles = self.rbac.list_roles().await?;
        for name in &new.roles {
            let role = roles
                .iter()
                .find(|r| &r.name == name)
                .ok_or_else(|| ProxyError::BadRequest(format!("unknown role '{name}'")))?;
            if let Some(p) = role
                .permissions
                .iter()
                .find(|p| !owner.permissions.covers(p))
            {
                return Err(ProxyError::Forbidden(format!(
                    "role '{name}' grants '{p}', which the key owner does not hold"
                )));
            }
        }
        let now = self.clock.now_ms();
        if new.expires_at_ms.is_some_and(|t| t <= now) {
            return Err(ProxyError::BadRequest("expiry is in the past".into()));
        }
        let secret = self.tokens.new_api_key();
        let prefix: String = secret[KEY_PREFIX.len()..]
            .chars()
            .take(PREFIX_LEN)
            .collect();
        let id = self
            .auth
            .create_api_key(
                owner.user_id,
                name,
                &prefix,
                &self.tokens.digest(&secret),
                now,
                new.expires_at_ms,
            )
            .await?;
        self.rbac
            .assign(SubjectRef::api_key(id), &new.roles, &new.permissions)
            .await?;
        self.service.invalidate();
        let mut roles = new.roles;
        roles.sort();
        let mut permissions = new.permissions;
        permissions.sort();
        Ok((
            secret,
            ApiKeyView {
                record: ApiKeyRecord {
                    id,
                    user_id: owner.user_id,
                    name: name.into(),
                    prefix,
                    created_at_ms: now,
                    last_used_at_ms: None,
                    expires_at_ms: new.expires_at_ms,
                    revoked_at_ms: None,
                },
                roles,
                permissions,
            },
        ))
    }
}

pub struct ListApiKeys {
    auth: Arc<dyn AuthRepository>,
    rbac: Arc<dyn RbacRepository>,
}

impl ListApiKeys {
    pub fn new(auth: Arc<dyn AuthRepository>, rbac: Arc<dyn RbacRepository>) -> Self {
        Self { auth, rbac }
    }

    /// The caller's own keys.
    pub async fn execute(&self, caller: &Principal) -> Result<Vec<ApiKeyView>, ProxyError> {
        let mut out = Vec::new();
        for record in self.auth.list_api_keys(Some(caller.user_id)).await? {
            let (roles, permissions) = self.rbac.direct_of(SubjectRef::api_key(record.id)).await?;
            out.push(ApiKeyView {
                record,
                roles,
                permissions,
            });
        }
        Ok(out)
    }
}

pub struct RevokeApiKey {
    service: Arc<AuthService>,
    auth: Arc<dyn AuthRepository>,
    clock: Arc<dyn Clock>,
}

impl RevokeApiKey {
    pub fn new(
        service: Arc<AuthService>,
        auth: Arc<dyn AuthRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            service,
            auth,
            clock,
        }
    }

    /// Revokes one of the caller's live keys; any other id is `NotFound`.
    pub async fn execute(&self, caller: &Principal, id: i64) -> Result<(), ProxyError> {
        let now = self.clock.now_ms();
        if !self
            .auth
            .revoke_api_key(id, Some(caller.user_id), now)
            .await?
        {
            return Err(ProxyError::NotFound(format!("no live key {id}")));
        }
        self.service.invalidate();
        Ok(())
    }
}

/// A user with their direct roles and permissions (no password hash).
#[derive(Debug, Clone, PartialEq)]
pub struct UserView {
    pub id: i64,
    pub username: String,
    pub is_active: bool,
    pub created_at_ms: i64,
    pub last_login_at_ms: Option<i64>,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewUser {
    pub username: String,
    pub password: String,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

/// `None` leaves a field unchanged.
#[derive(Debug, Clone, Default)]
pub struct UserUpdate {
    pub is_active: Option<bool>,
    pub password: Option<String>,
    pub roles: Option<Vec<String>>,
    pub permissions: Option<Vec<String>>,
}

pub struct ManageUsers {
    service: Arc<AuthService>,
    auth: Arc<dyn AuthRepository>,
    rbac: Arc<dyn RbacRepository>,
    hasher: Arc<dyn PasswordHasher>,
}

impl ManageUsers {
    pub fn new(
        service: Arc<AuthService>,
        auth: Arc<dyn AuthRepository>,
        rbac: Arc<dyn RbacRepository>,
        hasher: Arc<dyn PasswordHasher>,
    ) -> Self {
        Self {
            service,
            auth,
            rbac,
            hasher,
        }
    }

    async fn view(&self, u: UserRecord) -> Result<UserView, ProxyError> {
        let (roles, permissions) = self.rbac.direct_of(SubjectRef::user(u.id)).await?;
        Ok(UserView {
            id: u.id,
            username: u.username,
            is_active: u.is_active,
            created_at_ms: u.created_at_ms,
            last_login_at_ms: u.last_login_at_ms,
            roles,
            permissions,
        })
    }

    async fn get(&self, id: i64) -> Result<UserRecord, ProxyError> {
        self.auth
            .user_by_id(id)
            .await?
            .ok_or_else(|| ProxyError::NotFound(format!("no user {id}")))
    }

    async fn check_roles(&self, roles: &[String]) -> Result<(), ProxyError> {
        let known: Vec<String> = self
            .rbac
            .list_roles()
            .await?
            .into_iter()
            .map(|r| r.name)
            .collect();
        match roles.iter().find(|r| !known.contains(r)) {
            Some(r) => Err(ProxyError::BadRequest(format!("unknown role '{r}'"))),
            None => Ok(()),
        }
    }

    /// Whether these direct roles and permissions grant `users.manage`.
    fn manages(roles_db: &[Role], roles: &[String], permissions: &[String]) -> bool {
        permissions.iter().any(|p| p == "users.manage")
            || roles_db
                .iter()
                .filter(|r| roles.contains(&r.name))
                .any(|r| r.permissions.iter().any(|p| p == "users.manage"))
    }

    /// Refuses a change that would leave no active user able to manage users.
    async fn keep_a_user_manager(
        &self,
        target: &UserRecord,
        update: &UserUpdate,
    ) -> Result<(), ProxyError> {
        let roles_db = self.rbac.list_roles().await?;
        let (roles, permissions) = self.rbac.direct_of(SubjectRef::user(target.id)).await?;
        let before = target.is_active && Self::manages(&roles_db, &roles, &permissions);
        let after = update.is_active.unwrap_or(target.is_active)
            && Self::manages(
                &roles_db,
                update.roles.as_ref().unwrap_or(&roles),
                update.permissions.as_ref().unwrap_or(&permissions),
            );
        if !before || after {
            return Ok(());
        }
        for u in self.auth.list_users().await? {
            if u.id == target.id || !u.is_active {
                continue;
            }
            let (r, p) = self.rbac.direct_of(SubjectRef::user(u.id)).await?;
            if Self::manages(&roles_db, &r, &p) {
                return Ok(());
            }
        }
        Err(ProxyError::Conflict(
            "at least one active user must keep users.manage".into(),
        ))
    }

    pub async fn list(&self) -> Result<Vec<UserView>, ProxyError> {
        let mut out = Vec::new();
        for u in self.auth.list_users().await? {
            out.push(self.view(u).await?);
        }
        Ok(out)
    }

    pub async fn create(&self, new: NewUser) -> Result<UserView, ProxyError> {
        let username = new.username.trim();
        if username.is_empty() {
            return Err(ProxyError::BadRequest("a user needs a username".into()));
        }
        check_password(&new.password)?;
        check_permissions(&new.permissions)?;
        self.check_roles(&new.roles).await?;
        let id = self
            .auth
            .create_user(username, &self.hasher.hash(&new.password)?)
            .await?;
        self.rbac
            .assign(SubjectRef::user(id), &new.roles, &new.permissions)
            .await?;
        self.service.invalidate();
        let user = self.get(id).await?;
        self.view(user).await
    }

    pub async fn update(
        &self,
        caller: &Principal,
        id: i64,
        update: UserUpdate,
    ) -> Result<UserView, ProxyError> {
        let target = self.get(id).await?;
        if id == caller.user_id && update.is_active == Some(false) {
            return Err(ProxyError::BadRequest(
                "you cannot deactivate your own account".into(),
            ));
        }
        if let Some(p) = &update.permissions {
            check_permissions(p)?;
        }
        if let Some(r) = &update.roles {
            self.check_roles(r).await?;
        }
        self.keep_a_user_manager(&target, &update).await?;
        let password_hash = match &update.password {
            Some(p) => {
                check_password(p)?;
                Some(self.hasher.hash(p)?)
            }
            None => None,
        };
        let signs_out = update.is_active == Some(false) || password_hash.is_some();
        self.auth
            .update_user(id, update.is_active, password_hash)
            .await?;
        if update.roles.is_some() || update.permissions.is_some() {
            let subject = SubjectRef::user(id);
            let (roles, permissions) = self.rbac.direct_of(subject).await?;
            self.rbac
                .assign(
                    subject,
                    &update.roles.unwrap_or(roles),
                    &update.permissions.unwrap_or(permissions),
                )
                .await?;
        }
        if signs_out {
            self.auth.delete_user_sessions(id).await?;
        }
        self.service.invalidate();
        let user = self.get(id).await?;
        self.view(user).await
    }
}

pub struct ManageRoles {
    service: Arc<AuthService>,
    rbac: Arc<dyn RbacRepository>,
}

impl ManageRoles {
    pub fn new(service: Arc<AuthService>, rbac: Arc<dyn RbacRepository>) -> Self {
        Self { service, rbac }
    }

    pub async fn list(&self) -> Result<Vec<Role>, ProxyError> {
        self.rbac.list_roles().await
    }

    async fn non_admin(&self, id: i64) -> Result<(), ProxyError> {
        match self
            .rbac
            .list_roles()
            .await?
            .into_iter()
            .find(|r| r.id == id)
        {
            None => Err(ProxyError::NotFound(format!("no role {id}"))),
            Some(r) if r.name == ADMIN_ROLE => {
                Err(ProxyError::Conflict("the admin role is fixed".into()))
            }
            Some(_) => Ok(()),
        }
    }

    pub async fn create(&self, name: String, permissions: Vec<String>) -> Result<i64, ProxyError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ProxyError::BadRequest("a role needs a name".into()));
        }
        check_permissions(&permissions)?;
        let id = self.rbac.create_role(name, &permissions).await?;
        self.service.invalidate();
        Ok(id)
    }

    pub async fn set_permissions(
        &self,
        id: i64,
        permissions: Vec<String>,
    ) -> Result<(), ProxyError> {
        self.non_admin(id).await?;
        check_permissions(&permissions)?;
        self.rbac.set_role_permissions(id, &permissions).await?;
        self.service.invalidate();
        Ok(())
    }

    pub async fn delete(&self, id: i64) -> Result<(), ProxyError> {
        self.non_admin(id).await?;
        self.rbac.delete_role(id).await?;
        self.service.invalidate();
        Ok(())
    }
}
