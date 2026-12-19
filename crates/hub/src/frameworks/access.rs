//! `/auth/*` and the access API: login, sessions, keys, users and roles.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header::SET_COOKIE};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use hub_api::{
    ApiKeyPayload, CreateApiKeyRequest, CreateApiKeyResponse, CreateUserRequest, LoginRequest,
    LoginResponse, MeResponse, PermissionCatalogue, RolePayload, RoleRequest, UpdateUserRequest,
    UserPayload,
};
use parking_lot::Mutex;
use shared::application::ports::Clock;

use crate::application::auth::service::SESSION_TTL_MS;
use crate::application::auth::{
    ApiKeyView, AuthRepository, AuthService, Authenticator, CATALOGUE, CreateApiKey, ListApiKeys,
    ManageRoles, ManageUsers, NewKey, NewUser, PasswordHasher, Principal, RbacRepository,
    RevokeApiKey, TokenService, UserUpdate, UserView,
};
use crate::application::errors::ProxyError;
use crate::frameworks::auth::{SESSION_COOKIE, require_session, session_token, with_permissions};

const MAX_FAILURES: usize = 5;
const FAILURE_WINDOW_MS: i64 = 15 * 60_000;

/// Failed logins per key (`user:<name>`, `ip:<addr>`), in memory.
#[derive(Default)]
pub struct LoginLimiter {
    failures: Mutex<HashMap<String, Vec<i64>>>,
}

impl LoginLimiter {
    fn prune(map: &mut HashMap<String, Vec<i64>>, now: i64) {
        map.retain(|_, v| {
            v.retain(|t| now - t < FAILURE_WINDOW_MS);
            !v.is_empty()
        });
    }

    /// Seconds until a blocked key frees up, or `None` when none is blocked.
    pub fn blocked(&self, keys: &[String], now: i64) -> Option<u64> {
        let mut map = self.failures.lock();
        Self::prune(&mut map, now);
        keys.iter()
            .filter_map(|k| map.get(k))
            .filter(|v| v.len() >= MAX_FAILURES)
            .map(|v| v[v.len() - MAX_FAILURES] + FAILURE_WINDOW_MS - now)
            .max()
            .map(|ms| (ms.max(0) as u64).div_ceil(1000).max(1))
    }

    pub fn fail(&self, keys: &[String], now: i64) {
        let mut map = self.failures.lock();
        for k in keys {
            map.entry(k.clone()).or_default().push(now);
        }
    }

    pub fn clear(&self, key: &str) {
        self.failures.lock().remove(key);
    }
}

/// Everything the auth routes need.
pub struct Access {
    pub service: Arc<AuthService>,
    pub create_key: CreateApiKey,
    pub list_keys: ListApiKeys,
    pub revoke_key: RevokeApiKey,
    pub users: ManageUsers,
    pub roles: ManageRoles,
    pub limiter: LoginLimiter,
    clock: Arc<dyn Clock>,
}

impl Access {
    pub fn new(
        auth: Arc<dyn AuthRepository>,
        rbac: Arc<dyn RbacRepository>,
        hasher: Arc<dyn PasswordHasher>,
        tokens: Arc<dyn TokenService>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let service = Arc::new(AuthService::new(
            auth.clone(),
            rbac.clone(),
            hasher.clone(),
            tokens.clone(),
            clock.clone(),
        ));
        Self {
            create_key: CreateApiKey::new(
                service.clone(),
                auth.clone(),
                rbac.clone(),
                tokens,
                clock.clone(),
            ),
            list_keys: ListApiKeys::new(auth.clone(), rbac.clone()),
            revoke_key: RevokeApiKey::new(service.clone(), auth.clone(), clock.clone()),
            users: ManageUsers::new(service.clone(), auth, rbac.clone(), hasher),
            roles: ManageRoles::new(service.clone(), rbac),
            limiter: LoginLimiter::default(),
            service,
            clock,
        }
    }

    /// Empty in-memory store with argon2 and the system clock — for harnesses
    /// whose tests are not about auth.
    pub fn in_memory() -> Self {
        let repo = Arc::new(crate::adapters::storage::memory_auth::InMemoryAuthRepository::new());
        Self::new(
            repo.clone(),
            repo,
            Arc::new(crate::adapters::auth::Argon2Hasher),
            Arc::new(crate::adapters::auth::RandomTokens),
            Arc::new(shared::adapters::clock::SystemClock),
        )
    }
}

fn me(p: &Principal) -> MeResponse {
    MeResponse {
        id: p.user_id,
        username: p.username.clone(),
        permissions: p.permissions.names(),
    }
}

fn key_payload(v: ApiKeyView) -> ApiKeyPayload {
    ApiKeyPayload {
        id: v.record.id,
        name: v.record.name,
        prefix: v.record.prefix,
        created_at_ms: v.record.created_at_ms,
        last_used_at_ms: v.record.last_used_at_ms,
        expires_at_ms: v.record.expires_at_ms,
        revoked_at_ms: v.record.revoked_at_ms,
        roles: v.roles,
        permissions: v.permissions,
    }
}

fn user_payload(v: UserView) -> UserPayload {
    UserPayload {
        id: v.id,
        username: v.username,
        is_active: v.is_active,
        created_at_ms: v.created_at_ms,
        last_login_at_ms: v.last_login_at_ms,
        roles: v.roles,
        permissions: v.permissions,
    }
}

/// The client address: the rightmost `X-Forwarded-For` entry (the one the
/// reverse proxy appended), else the TCP peer.
fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| peer.map(|p| p.ip().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

fn session_cookie(token: &str, max_age_secs: i64) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age_secs}"
    ))
    .expect("token is base62")
}

#[utoipa::path(
    post,
    path = "/auth/login",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Signed in; also sets the session cookie", body = LoginResponse),
        (status = 401, description = "Wrong username or password"),
        (status = 429, description = "Too many failed attempts for this username or address"),
    ),
    tag = "Auth"
)]
pub async fn login_handler(
    State(a): State<Arc<Access>>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<Response, ProxyError> {
    let now = a.clock.now_ms();
    let user_key = format!("user:{}", body.username.trim().to_lowercase());
    let keys = [
        user_key.clone(),
        format!("ip:{}", client_ip(&headers, peer.map(|c| c.0))),
    ];
    if let Some(retry_after_secs) = a.limiter.blocked(&keys, now) {
        return Err(ProxyError::TooManyRequests { retry_after_secs });
    }
    match a.service.login(body.username.trim(), &body.password).await {
        Ok((token, principal)) => {
            a.limiter.clear(&user_key);
            let mut resp = Json(LoginResponse {
                user: me(&principal),
                token: token.clone(),
            })
            .into_response();
            resp.headers_mut()
                .insert(SET_COOKIE, session_cookie(&token, SESSION_TTL_MS / 1000));
            Ok(resp)
        }
        Err(e @ ProxyError::Unauthorized(_)) => {
            a.limiter.fail(&keys, now);
            Err(e)
        }
        Err(e) => Err(e),
    }
}

#[utoipa::path(
    post,
    path = "/auth/logout",
    responses((status = 204, description = "Signed out; the session cookie is cleared")),
    tag = "Auth"
)]
pub async fn logout_handler(
    State(a): State<Arc<Access>>,
    headers: HeaderMap,
) -> Result<Response, ProxyError> {
    if let Some(token) = session_token(&headers) {
        a.service.logout(&token).await?;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(SET_COOKIE, session_cookie("", 0));
    Ok(resp)
}

#[utoipa::path(
    get,
    path = "/auth/me",
    responses(
        (status = 200, description = "The signed-in user", body = MeResponse),
        (status = 401, description = "Not signed in"),
    ),
    tag = "Auth"
)]
pub async fn me_handler(Extension(p): Extension<Principal>) -> Json<MeResponse> {
    Json(me(&p))
}

#[utoipa::path(
    get,
    path = "/admin/keys",
    responses((status = 200, description = "The caller's API keys", body = Vec<ApiKeyPayload>)),
    tag = "Access"
)]
pub async fn list_keys_handler(
    State(a): State<Arc<Access>>,
    Extension(p): Extension<Principal>,
) -> Result<Json<Vec<ApiKeyPayload>>, ProxyError> {
    let keys = a.list_keys.execute(&p).await?;
    Ok(Json(keys.into_iter().map(key_payload).collect()))
}

#[utoipa::path(
    post,
    path = "/admin/keys",
    request_body = CreateApiKeyRequest,
    responses(
        (status = 201, description = "Created; `key` is shown only this once", body = CreateApiKeyResponse),
        (status = 400, description = "No permission or role, unknown name, or past expiry"),
        (status = 403, description = "A permission the caller does not hold"),
    ),
    tag = "Access"
)]
pub async fn create_key_handler(
    State(a): State<Arc<Access>>,
    Extension(p): Extension<Principal>,
    Json(body): Json<CreateApiKeyRequest>,
) -> Result<(StatusCode, Json<CreateApiKeyResponse>), ProxyError> {
    let (key, view) = a
        .create_key
        .execute(
            &p,
            NewKey {
                name: body.name,
                expires_at_ms: body.expires_at_ms,
                roles: body.roles,
                permissions: body.permissions,
            },
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateApiKeyResponse {
            key,
            record: key_payload(view),
        }),
    ))
}

#[utoipa::path(
    delete,
    path = "/admin/keys/{id}",
    params(("id" = i64, Path, description = "Key id")),
    responses(
        (status = 204, description = "Revoked"),
        (status = 404, description = "No live key of the caller with this id"),
    ),
    tag = "Access"
)]
pub async fn revoke_key_handler(
    State(a): State<Arc<Access>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ProxyError> {
    a.revoke_key.execute(&p, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/admin/users",
    responses((status = 200, description = "Every user", body = Vec<UserPayload>)),
    tag = "Access"
)]
pub async fn list_users_handler(
    State(a): State<Arc<Access>>,
) -> Result<Json<Vec<UserPayload>>, ProxyError> {
    let users = a.users.list().await?;
    Ok(Json(users.into_iter().map(user_payload).collect()))
}

#[utoipa::path(
    post,
    path = "/admin/users",
    request_body = CreateUserRequest,
    responses(
        (status = 201, description = "Created", body = UserPayload),
        (status = 409, description = "Username taken"),
    ),
    tag = "Access"
)]
pub async fn create_user_handler(
    State(a): State<Arc<Access>>,
    Json(body): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserPayload>), ProxyError> {
    let user = a
        .users
        .create(NewUser {
            username: body.username,
            password: body.password,
            roles: body.roles,
            permissions: body.permissions,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(user_payload(user))))
}

#[utoipa::path(
    put,
    path = "/admin/users/{id}",
    params(("id" = i64, Path, description = "User id")),
    request_body = UpdateUserRequest,
    responses(
        (status = 200, description = "Updated", body = UserPayload),
        (status = 404, description = "No such user"),
    ),
    tag = "Access"
)]
pub async fn update_user_handler(
    State(a): State<Arc<Access>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
    Json(body): Json<UpdateUserRequest>,
) -> Result<Json<UserPayload>, ProxyError> {
    let user = a
        .users
        .update(
            &p,
            id,
            UserUpdate {
                is_active: body.is_active,
                password: body.password,
                roles: body.roles,
                permissions: body.permissions,
            },
        )
        .await?;
    Ok(Json(user_payload(user)))
}

#[utoipa::path(
    get,
    path = "/admin/roles",
    responses((status = 200, description = "Every role", body = Vec<RolePayload>)),
    tag = "Access"
)]
pub async fn list_roles_handler(
    State(a): State<Arc<Access>>,
) -> Result<Json<Vec<RolePayload>>, ProxyError> {
    let roles = a.roles.list().await?;
    Ok(Json(
        roles
            .into_iter()
            .map(|r| RolePayload {
                id: r.id,
                name: r.name,
                permissions: r.permissions,
            })
            .collect(),
    ))
}

#[utoipa::path(
    post,
    path = "/admin/roles",
    request_body = RoleRequest,
    responses(
        (status = 201, description = "Created", body = RolePayload),
        (status = 409, description = "Name taken"),
    ),
    tag = "Access"
)]
pub async fn create_role_handler(
    State(a): State<Arc<Access>>,
    Json(body): Json<RoleRequest>,
) -> Result<(StatusCode, Json<RolePayload>), ProxyError> {
    let id = a
        .roles
        .create(body.name.clone(), body.permissions.clone())
        .await?;
    let mut permissions = body.permissions;
    permissions.sort();
    permissions.dedup();
    Ok((
        StatusCode::CREATED,
        Json(RolePayload {
            id,
            name: body.name.trim().to_string(),
            permissions,
        }),
    ))
}

#[utoipa::path(
    put,
    path = "/admin/roles/{id}",
    params(("id" = i64, Path, description = "Role id")),
    request_body = RoleRequest,
    responses(
        (status = 204, description = "Permissions replaced"),
        (status = 409, description = "The admin role is fixed"),
    ),
    tag = "Access"
)]
pub async fn update_role_handler(
    State(a): State<Arc<Access>>,
    Path(id): Path<i64>,
    Json(body): Json<RoleRequest>,
) -> Result<StatusCode, ProxyError> {
    a.roles.set_permissions(id, body.permissions).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/admin/roles/{id}",
    params(("id" = i64, Path, description = "Role id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 409, description = "The admin role is fixed"),
    ),
    tag = "Access"
)]
pub async fn delete_role_handler(
    State(a): State<Arc<Access>>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ProxyError> {
    a.roles.delete(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/admin/permissions",
    responses((status = 200, description = "The seeded permission catalogue", body = PermissionCatalogue)),
    tag = "Access"
)]
pub async fn permissions_handler() -> Json<PermissionCatalogue> {
    Json(PermissionCatalogue {
        names: CATALOGUE.iter().map(|s| s.to_string()).collect(),
    })
}

/// `/auth/*`, `/admin/keys`, `/admin/users`, `/admin/roles`,
/// `/admin/permissions`. Everything but login needs a session.
pub fn build_access_router(access: Arc<Access>, authenticator: Arc<dyn Authenticator>) -> Router {
    let public = Router::new()
        .route("/auth/login", post(login_handler))
        .with_state(access.clone());
    let session = Router::new()
        .route("/auth/logout", post(logout_handler))
        .route("/auth/me", get(me_handler));
    let keys = with_permissions(
        Router::new()
            .route(
                "/admin/keys",
                get(list_keys_handler).post(create_key_handler),
            )
            .route("/admin/keys/:id", axum::routing::delete(revoke_key_handler)),
        &["keys.manage"],
    );
    let users = with_permissions(
        Router::new()
            .route(
                "/admin/users",
                get(list_users_handler).post(create_user_handler),
            )
            .route("/admin/users/:id", put(update_user_handler))
            .route(
                "/admin/roles",
                get(list_roles_handler).post(create_role_handler),
            )
            .route(
                "/admin/roles/:id",
                put(update_role_handler).delete(delete_role_handler),
            )
            .route("/admin/permissions", get(permissions_handler)),
        &["users.manage"],
    );
    let protected = session
        .merge(keys)
        .merge(users)
        .with_state(access)
        .route_layer(axum::middleware::from_fn_with_state(
            authenticator,
            require_session,
        ));
    public.merge(protected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_blocks_after_five_failures_until_the_window_passes() {
        let l = LoginLimiter::default();
        let keys = ["user:a".to_string()];
        for i in 0..4 {
            l.fail(&keys, i);
        }
        assert_eq!(l.blocked(&keys, 10), None);
        l.fail(&keys, 100);
        assert_eq!(l.blocked(&keys, 100), Some(900));
        assert_eq!(l.blocked(&keys, FAILURE_WINDOW_MS + 1), None);
        l.clear("user:a");
        assert_eq!(l.blocked(&keys, 200), None);
    }

    #[test]
    fn client_ip_takes_the_rightmost_forwarded_entry() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 2.2.2.2"),
        );
        assert_eq!(client_ip(&h, None), "2.2.2.2");
        let peer: SocketAddr = "9.9.9.9:1".parse().unwrap();
        assert_eq!(client_ip(&HeaderMap::new(), Some(peer)), "9.9.9.9");
    }
}
