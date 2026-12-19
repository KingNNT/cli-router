//! `muse_bridge` table: tokens and the job timeout for the muse.ai bridge.

use std::sync::Mutex;

use base64::Engine;
use rusqlite::{Connection, OptionalExtension};

use crate::application::errors::ProxyError;
use crate::application::ports::MuseBridgeSettings;
use crate::application::ports::muse_bridge::{
    DEFAULT_JOB_TIMEOUT_SECS, MAX_JOB_TIMEOUT_SECS, MIN_JOB_TIMEOUT_SECS,
};

const BRIDGE_TOKEN: &str = "bridge_token";
const MCP_TOKEN: &str = "mcp_token";
const JOB_TIMEOUT: &str = "job_timeout_secs";

pub struct SqliteMuseBridgeStore {
    conn: Mutex<Connection>,
}

impl SqliteMuseBridgeStore {
    /// `conn` must already be migrated (`ensure_current`).
    pub fn new(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
        }
    }

    fn get(&self, key: &str) -> Result<Option<String>, ProxyError> {
        let conn = self.conn.lock().expect("muse bridge store lock");
        Ok(conn
            .query_row("SELECT value FROM muse_bridge WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), ProxyError> {
        let conn = self.conn.lock().expect("muse bridge store lock");
        conn.execute(
            "INSERT INTO muse_bridge (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Returns the stored token, creating it if absent. `INSERT OR IGNORE`
    /// keeps two first callers from ending up with different tokens.
    fn token(&self, key: &str) -> Result<String, ProxyError> {
        if let Some(t) = self.get(key)? {
            return Ok(t);
        }
        {
            let conn = self.conn.lock().expect("muse bridge store lock");
            conn.execute(
                "INSERT OR IGNORE INTO muse_bridge (key, value) VALUES (?1, ?2)",
                [key, &new_token()],
            )?;
        }
        Ok(self.get(key)?.unwrap_or_default())
    }
}

/// 32 random bytes (two v4 UUIDs), base64url without padding.
pub fn new_token() -> String {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

impl MuseBridgeSettings for SqliteMuseBridgeStore {
    fn bridge_token(&self) -> Result<String, ProxyError> {
        self.token(BRIDGE_TOKEN)
    }

    fn mcp_token(&self) -> Result<String, ProxyError> {
        self.token(MCP_TOKEN)
    }

    fn rotate_tokens(&self) -> Result<(), ProxyError> {
        self.set(BRIDGE_TOKEN, &new_token())?;
        self.set(MCP_TOKEN, &new_token())
    }

    fn job_timeout_secs(&self) -> Result<u64, ProxyError> {
        Ok(self
            .get(JOB_TIMEOUT)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_JOB_TIMEOUT_SECS))
    }

    fn set_job_timeout_secs(&self, secs: u64) -> Result<(), ProxyError> {
        if !(MIN_JOB_TIMEOUT_SECS..=MAX_JOB_TIMEOUT_SECS).contains(&secs) {
            return Err(ProxyError::BadRequest(format!(
                "job timeout must be between {MIN_JOB_TIMEOUT_SECS} and {MAX_JOB_TIMEOUT_SECS} seconds"
            )));
        }
        self.set(JOB_TIMEOUT, &secs.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::storage::{DbConfigRepository, ensure_current};
    use crate::application::ports::ConfigRepository;

    fn temp_db() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("muse-bridge-{}.db", uuid::Uuid::new_v4()))
    }

    fn store_at(path: &std::path::Path) -> SqliteMuseBridgeStore {
        let conn = Connection::open(path).unwrap();
        ensure_current(&conn).unwrap();
        SqliteMuseBridgeStore::new(conn)
    }

    #[test]
    fn tokens_are_created_once_and_stable() {
        let path = temp_db();
        let store = store_at(&path);
        let a = store.bridge_token().unwrap();
        assert_eq!(a.len(), 43);
        assert_eq!(store.bridge_token().unwrap(), a);
        assert_ne!(store.mcp_token().unwrap(), a);
        // A second store on the same file sees the same token.
        assert_eq!(store_at(&path).bridge_token().unwrap(), a);
    }

    #[test]
    fn rotate_changes_both_tokens() {
        let store = store_at(&temp_db());
        let (b, m) = (store.bridge_token().unwrap(), store.mcp_token().unwrap());
        store.rotate_tokens().unwrap();
        assert_ne!(store.bridge_token().unwrap(), b);
        assert_ne!(store.mcp_token().unwrap(), m);
    }

    #[test]
    fn timeout_defaults_to_900_and_validates() {
        let store = store_at(&temp_db());
        assert_eq!(store.job_timeout_secs().unwrap(), 900);
        assert!(matches!(
            store.set_job_timeout_secs(30),
            Err(ProxyError::BadRequest(_))
        ));
        assert!(store.set_job_timeout_secs(7201).is_err());
        store.set_job_timeout_secs(600).unwrap();
        assert_eq!(store.job_timeout_secs().unwrap(), 600);
    }

    #[test]
    fn tokens_survive_config_save() {
        let path = temp_db();
        let store = store_at(&path);
        let token = store.mcp_token().unwrap();
        let repo =
            DbConfigRepository::new(Connection::open(&path).unwrap(), path.display().to_string());
        let cfg = repo.load().unwrap();
        repo.save(&cfg).unwrap();
        assert_eq!(store.mcp_token().unwrap(), token);
    }
}
