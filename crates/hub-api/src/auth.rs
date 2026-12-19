//! Wire types for `/auth/*` and the access API (`/admin/keys`,
//! `/admin/users`, `/admin/roles`, `/admin/permissions`).

use serde::{Deserialize, Serialize};

/// `POST /auth/login`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

/// `GET /auth/me`, and the user part of a login response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MeResponse {
    pub id: i64,
    pub username: String,
    /// Effective permissions (direct ∪ roles), sorted.
    pub permissions: Vec<String>,
}

/// `POST /auth/login` response. The same token is also set as the
/// `llm_hub_session` cookie; clients without cookies (the TUI) send it as
/// `Authorization: Bearer`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LoginResponse {
    pub token: String,
    pub user: MeResponse,
}

/// One virtual API key. The secret itself is never listed.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ApiKeyPayload {
    pub id: i64,
    pub name: String,
    /// First 8 characters after `sk-hub-`, to recognise the key.
    pub prefix: String,
    pub created_at_ms: i64,
    pub last_used_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

/// `POST /admin/keys`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CreateApiKeyRequest {
    pub name: String,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub roles: Vec<String>,
    /// e.g. `llm.invoke:glm-*`, `usage.ingest`.
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// `POST /admin/keys` response: `key` is shown only this once.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CreateApiKeyResponse {
    pub key: String,
    pub record: ApiKeyPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UserPayload {
    pub id: i64,
    pub username: String,
    pub is_active: bool,
    pub created_at_ms: i64,
    pub last_login_at_ms: Option<i64>,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

/// `POST /admin/users`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// `PUT /admin/users/{id}` — omitted fields stay unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UpdateUserRequest {
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub roles: Option<Vec<String>>,
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RolePayload {
    pub id: i64,
    pub name: String,
    pub permissions: Vec<String>,
}

/// `POST /admin/roles` and `PUT /admin/roles/{id}` (the name is ignored on
/// update).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RoleRequest {
    pub name: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// `GET /admin/permissions`: the seeded catalogue. `llm.invoke:<glob>`
/// names beyond `llm.invoke:*` are free-form.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PermissionCatalogue {
    pub names: Vec<String>,
}
