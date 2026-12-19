//! `PgAuthRepository` — users, sessions, API keys and RBAC in Postgres.
//!
//! Timestamps cross the ports as epoch milliseconds and are stored as
//! `timestamptz`. Permission rows are created on demand when assigned.

use async_trait::async_trait;
use sqlx::{PgConnection, PgPool};

use crate::application::auth::{AuthRepository, RbacRepository};
use crate::application::errors::ProxyError;
use crate::domain::auth::{ApiKeyRecord, Role, SessionRecord, SubjectRef, UserRecord};

pub struct PgAuthRepository {
    pool: PgPool,
}

impl PgAuthRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Epoch ms as the `float8` that `to_timestamp($n / 1000)` takes.
fn ms(v: i64) -> f64 {
    v.clamp(-62_135_596_800_000, 253_402_300_799_999) as f64
}

/// A unique violation becomes `Conflict(message)`; anything else stays a
/// database error.
fn conflict_on_unique(e: sqlx::Error, message: impl FnOnce() -> String) -> ProxyError {
    if let sqlx::Error::Database(d) = &e
        && d.code().as_deref() == Some("23505")
    {
        return ProxyError::Conflict(message());
    }
    ProxyError::Database(e)
}

async fn ensure_permissions(conn: &mut PgConnection, names: &[String]) -> Result<(), ProxyError> {
    sqlx::query!(
        "INSERT INTO permissions (name) SELECT unnest($1::text[]) ON CONFLICT (name) DO NOTHING",
        names
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn replace_role_permissions(
    conn: &mut PgConnection,
    role_id: i64,
    names: &[String],
) -> Result<(), ProxyError> {
    ensure_permissions(conn, names).await?;
    sqlx::query!(
        "DELETE FROM role_has_permissions WHERE role_id = $1",
        role_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO role_has_permissions (role_id, permission_id)
         SELECT $1, id FROM permissions WHERE name = ANY($2)",
        role_id,
        names
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[async_trait]
impl AuthRepository for PgAuthRepository {
    async fn count_users(&self) -> Result<u64, ProxyError> {
        let n = sqlx::query_scalar!("SELECT count(*) AS \"n!\" FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(n.max(0) as u64)
    }

    async fn create_user(&self, username: &str, password_hash: &str) -> Result<i64, ProxyError> {
        sqlx::query_scalar!(
            "INSERT INTO users (username, password_hash) VALUES ($1, $2) RETURNING id",
            username,
            password_hash
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_on_unique(e, || format!("user '{username}' already exists")))
    }

    async fn user_by_username(&self, username: &str) -> Result<Option<UserRecord>, ProxyError> {
        let row = sqlx::query!(
            "SELECT id, username, password_hash, is_active,
                    (extract(epoch FROM created_at) * 1000)::int8 AS \"created_at_ms!\",
                    (extract(epoch FROM last_login_at) * 1000)::int8 AS last_login_at_ms
             FROM users WHERE username = $1",
            username
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| UserRecord {
            id: r.id,
            username: r.username,
            password_hash: r.password_hash,
            is_active: r.is_active,
            created_at_ms: r.created_at_ms,
            last_login_at_ms: r.last_login_at_ms,
        }))
    }

    async fn user_by_id(&self, id: i64) -> Result<Option<UserRecord>, ProxyError> {
        let row = sqlx::query!(
            "SELECT id, username, password_hash, is_active,
                    (extract(epoch FROM created_at) * 1000)::int8 AS \"created_at_ms!\",
                    (extract(epoch FROM last_login_at) * 1000)::int8 AS last_login_at_ms
             FROM users WHERE id = $1",
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| UserRecord {
            id: r.id,
            username: r.username,
            password_hash: r.password_hash,
            is_active: r.is_active,
            created_at_ms: r.created_at_ms,
            last_login_at_ms: r.last_login_at_ms,
        }))
    }

    async fn list_users(&self) -> Result<Vec<UserRecord>, ProxyError> {
        let rows = sqlx::query!(
            "SELECT id, username, password_hash, is_active,
                    (extract(epoch FROM created_at) * 1000)::int8 AS \"created_at_ms!\",
                    (extract(epoch FROM last_login_at) * 1000)::int8 AS last_login_at_ms
             FROM users ORDER BY id"
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| UserRecord {
                id: r.id,
                username: r.username,
                password_hash: r.password_hash,
                is_active: r.is_active,
                created_at_ms: r.created_at_ms,
                last_login_at_ms: r.last_login_at_ms,
            })
            .collect())
    }

    async fn update_user(
        &self,
        id: i64,
        is_active: Option<bool>,
        password_hash: Option<String>,
    ) -> Result<(), ProxyError> {
        sqlx::query!(
            "UPDATE users SET is_active = COALESCE($2, is_active),
                              password_hash = COALESCE($3, password_hash)
             WHERE id = $1",
            id,
            is_active,
            password_hash
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn touch_login(&self, id: i64, now_ms: i64) -> Result<(), ProxyError> {
        sqlx::query!(
            "UPDATE users SET last_login_at = to_timestamp($2::float8 / 1000) WHERE id = $1",
            id,
            ms(now_ms)
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn create_session(
        &self,
        user_id: i64,
        token_hash: &str,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<i64, ProxyError> {
        let id = sqlx::query_scalar!(
            "INSERT INTO sessions (user_id, token_hash, created_at, last_seen_at, expires_at)
             VALUES ($1, $2, to_timestamp($3::float8 / 1000), to_timestamp($3::float8 / 1000),
                     to_timestamp($4::float8 / 1000))
             RETURNING id",
            user_id,
            token_hash,
            ms(now_ms),
            ms(expires_at_ms)
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    async fn session_by_hash(&self, token_hash: &str) -> Result<Option<SessionRecord>, ProxyError> {
        let row = sqlx::query!(
            "SELECT id, user_id,
                    (extract(epoch FROM expires_at) * 1000)::int8 AS \"expires_at_ms!\",
                    (extract(epoch FROM last_seen_at) * 1000)::int8 AS \"last_seen_at_ms!\"
             FROM sessions WHERE token_hash = $1",
            token_hash
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| SessionRecord {
            id: r.id,
            user_id: r.user_id,
            expires_at_ms: r.expires_at_ms,
            last_seen_at_ms: r.last_seen_at_ms,
        }))
    }

    async fn extend_session(
        &self,
        id: i64,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<(), ProxyError> {
        sqlx::query!(
            "UPDATE sessions SET last_seen_at = to_timestamp($2::float8 / 1000),
                                 expires_at = to_timestamp($3::float8 / 1000)
             WHERE id = $1",
            id,
            ms(now_ms),
            ms(expires_at_ms)
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn delete_session(&self, token_hash: &str) -> Result<(), ProxyError> {
        sqlx::query!("DELETE FROM sessions WHERE token_hash = $1", token_hash)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn delete_user_sessions(&self, user_id: i64) -> Result<(), ProxyError> {
        sqlx::query!("DELETE FROM sessions WHERE user_id = $1", user_id)
            .execute(&self.pool)
            .await?;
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
        let expires = expires_at_ms.map(ms);
        let id = sqlx::query_scalar!(
            "INSERT INTO api_keys (user_id, name, prefix, key_hash, created_at, expires_at)
             VALUES ($1, $2, $3, $4, to_timestamp($5::float8 / 1000),
                     to_timestamp($6::float8 / 1000))
             RETURNING id",
            user_id,
            name,
            prefix,
            key_hash,
            ms(now_ms),
            expires
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    async fn api_key_by_hash(&self, key_hash: &str) -> Result<Option<ApiKeyRecord>, ProxyError> {
        let row = sqlx::query!(
            "SELECT id, user_id, name, prefix,
                    (extract(epoch FROM created_at) * 1000)::int8 AS \"created_at_ms!\",
                    (extract(epoch FROM last_used_at) * 1000)::int8 AS last_used_at_ms,
                    (extract(epoch FROM expires_at) * 1000)::int8 AS expires_at_ms,
                    (extract(epoch FROM revoked_at) * 1000)::int8 AS revoked_at_ms
             FROM api_keys WHERE key_hash = $1",
            key_hash
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| ApiKeyRecord {
            id: r.id,
            user_id: r.user_id,
            name: r.name,
            prefix: r.prefix,
            created_at_ms: r.created_at_ms,
            last_used_at_ms: r.last_used_at_ms,
            expires_at_ms: r.expires_at_ms,
            revoked_at_ms: r.revoked_at_ms,
        }))
    }

    async fn list_api_keys(&self, user_id: Option<i64>) -> Result<Vec<ApiKeyRecord>, ProxyError> {
        let rows = sqlx::query!(
            "SELECT id, user_id, name, prefix,
                    (extract(epoch FROM created_at) * 1000)::int8 AS \"created_at_ms!\",
                    (extract(epoch FROM last_used_at) * 1000)::int8 AS last_used_at_ms,
                    (extract(epoch FROM expires_at) * 1000)::int8 AS expires_at_ms,
                    (extract(epoch FROM revoked_at) * 1000)::int8 AS revoked_at_ms
             FROM api_keys WHERE ($1::int8 IS NULL OR user_id = $1) ORDER BY id",
            user_id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ApiKeyRecord {
                id: r.id,
                user_id: r.user_id,
                name: r.name,
                prefix: r.prefix,
                created_at_ms: r.created_at_ms,
                last_used_at_ms: r.last_used_at_ms,
                expires_at_ms: r.expires_at_ms,
                revoked_at_ms: r.revoked_at_ms,
            })
            .collect())
    }

    async fn revoke_api_key(
        &self,
        id: i64,
        user_id: Option<i64>,
        now_ms: i64,
    ) -> Result<bool, ProxyError> {
        let done = sqlx::query!(
            "UPDATE api_keys SET revoked_at = to_timestamp($3::float8 / 1000)
             WHERE id = $1 AND revoked_at IS NULL AND ($2::int8 IS NULL OR user_id = $2)",
            id,
            user_id,
            ms(now_ms)
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    async fn touch_api_key(&self, id: i64, now_ms: i64) -> Result<(), ProxyError> {
        sqlx::query!(
            "UPDATE api_keys SET last_used_at = to_timestamp($2::float8 / 1000) WHERE id = $1",
            id,
            ms(now_ms)
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[async_trait]
impl RbacRepository for PgAuthRepository {
    async fn permissions_of(&self, subject: SubjectRef) -> Result<Vec<String>, ProxyError> {
        let kind = subject.kind.as_str();
        let names = sqlx::query_scalar!(
            "SELECT p.name AS \"name!\" FROM permissions p
             JOIN model_has_permissions mp ON mp.permission_id = p.id
             WHERE mp.model_type = $1 AND mp.model_id = $2
             UNION
             SELECT p.name FROM permissions p
             JOIN role_has_permissions rp ON rp.permission_id = p.id
             JOIN model_has_roles mr ON mr.role_id = rp.role_id
             WHERE mr.model_type = $1 AND mr.model_id = $2
             ORDER BY 1",
            kind,
            subject.id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(names)
    }

    async fn direct_of(
        &self,
        subject: SubjectRef,
    ) -> Result<(Vec<String>, Vec<String>), ProxyError> {
        let kind = subject.kind.as_str();
        let roles = sqlx::query_scalar!(
            "SELECT r.name FROM roles r JOIN model_has_roles mr ON mr.role_id = r.id
             WHERE mr.model_type = $1 AND mr.model_id = $2 ORDER BY r.name",
            kind,
            subject.id
        )
        .fetch_all(&self.pool)
        .await?;
        let permissions = sqlx::query_scalar!(
            "SELECT p.name FROM permissions p
             JOIN model_has_permissions mp ON mp.permission_id = p.id
             WHERE mp.model_type = $1 AND mp.model_id = $2 ORDER BY p.name",
            kind,
            subject.id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok((roles, permissions))
    }

    async fn list_roles(&self) -> Result<Vec<Role>, ProxyError> {
        let rows = sqlx::query!(
            "SELECT r.id, r.name,
                    COALESCE(array_agg(p.name ORDER BY p.name)
                             FILTER (WHERE p.name IS NOT NULL), '{}') AS \"permissions!\"
             FROM roles r
             LEFT JOIN role_has_permissions rp ON rp.role_id = r.id
             LEFT JOIN permissions p ON p.id = rp.permission_id
             GROUP BY r.id ORDER BY r.id"
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Role {
                id: r.id,
                name: r.name,
                permissions: r.permissions,
            })
            .collect())
    }

    async fn create_role(&self, name: &str, permissions: &[String]) -> Result<i64, ProxyError> {
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query_scalar!("INSERT INTO roles (name) VALUES ($1) RETURNING id", name)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| conflict_on_unique(e, || format!("role '{name}' already exists")))?;
        replace_role_permissions(&mut tx, id, permissions).await?;
        tx.commit().await?;
        Ok(id)
    }

    async fn set_role_permissions(
        &self,
        role_id: i64,
        permissions: &[String],
    ) -> Result<(), ProxyError> {
        let mut tx = self.pool.begin().await?;
        replace_role_permissions(&mut tx, role_id, permissions).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn delete_role(&self, role_id: i64) -> Result<(), ProxyError> {
        let done = sqlx::query!(
            "DELETE FROM roles WHERE id = $1 AND name <> 'admin'",
            role_id
        )
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            let is_admin = sqlx::query_scalar!(
                "SELECT EXISTS (SELECT 1 FROM roles WHERE id = $1 AND name = 'admin') AS \"x!\"",
                role_id
            )
            .fetch_one(&self.pool)
            .await?;
            if is_admin {
                return Err(ProxyError::Conflict(
                    "the admin role cannot be deleted".into(),
                ));
            }
        }
        Ok(())
    }

    async fn assign(
        &self,
        subject: SubjectRef,
        roles: &[String],
        permissions: &[String],
    ) -> Result<(), ProxyError> {
        let kind = subject.kind.as_str();
        let mut tx = self.pool.begin().await?;
        let found = sqlx::query!("SELECT id, name FROM roles WHERE name = ANY($1)", roles)
            .fetch_all(&mut *tx)
            .await?;
        if let Some(missing) = roles.iter().find(|n| !found.iter().any(|f| &f.name == *n)) {
            return Err(ProxyError::BadRequest(format!("unknown role '{missing}'")));
        }
        let role_ids: Vec<i64> = found.iter().map(|f| f.id).collect();
        sqlx::query!(
            "DELETE FROM model_has_roles WHERE model_type = $1 AND model_id = $2",
            kind,
            subject.id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO model_has_roles (role_id, model_type, model_id)
             SELECT unnest($1::int8[]), $2, $3",
            &role_ids,
            kind,
            subject.id
        )
        .execute(&mut *tx)
        .await?;
        ensure_permissions(&mut tx, permissions).await?;
        sqlx::query!(
            "DELETE FROM model_has_permissions WHERE model_type = $1 AND model_id = $2",
            kind,
            subject.id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO model_has_permissions (permission_id, model_type, model_id)
             SELECT id, $2, $3 FROM permissions WHERE name = ANY($1)",
            permissions,
            kind,
            subject.id
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
