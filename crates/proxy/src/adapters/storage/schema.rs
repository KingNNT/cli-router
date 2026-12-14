//! Schema definition and migration runner. Hand-rolled, uses `PRAGMA user_version`.

use rusqlite::{Connection, Error};

use super::legacy_migration::{copy_legacy_model_list, migrate_legacy_model_list};

const MIGRATIONS: &[(i32, &str)] = &[
    (1, MIGRATION_V1),
    (2, MIGRATION_V2),
    (3, MIGRATION_V3),
    (4, MIGRATION_V4),
    (5, MIGRATION_V5),
    (6, MIGRATION_V6),
    (7, MIGRATION_V7),
    (8, MIGRATION_V8),
    (9, MIGRATION_V9),
    (10, MIGRATION_V10),
    (11, MIGRATION_V11),
    (12, MIGRATION_V12),
    (13, MIGRATION_V13),
    (14, MIGRATION_V14),
    (15, MIGRATION_V15),
    (16, MIGRATION_V16),
    (17, MIGRATION_V17),
    (18, MIGRATION_V18),
    (19, MIGRATION_V19),
];

const MIGRATION_V1: &str = r#"
CREATE TABLE users (
    id          INTEGER PRIMARY KEY,
    external_id TEXT UNIQUE NOT NULL,
    created_at  INTEGER NOT NULL
);

INSERT INTO users (external_id, created_at)
VALUES ('local', CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER));

CREATE TABLE api_keys (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id),
    name         TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE TABLE requests (
    id                       TEXT PRIMARY KEY,
    user_id                  INTEGER NOT NULL REFERENCES users(id),
    api_key_id               INTEGER REFERENCES api_keys(id),
    provider                 TEXT NOT NULL,
    model                    TEXT NOT NULL,
    status                   TEXT NOT NULL,
    started_at               INTEGER NOT NULL,
    finished_at              INTEGER,
    error_message            TEXT,
    input_tokens             INTEGER,
    output_tokens            INTEGER,
    cache_read_tokens        INTEGER,
    cache_creation_tokens    INTEGER,
    cost_usd                 REAL
);

CREATE INDEX idx_requests_user_started ON requests(user_id, started_at DESC);
CREATE INDEX idx_requests_model        ON requests(model);
"#;

const MIGRATION_V2: &str = r#"
ALTER TABLE requests ADD COLUMN translation_direction TEXT;
"#;

const MIGRATION_V3: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS providers (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    name              TEXT NOT NULL UNIQUE,
    kind              TEXT NOT NULL,
    base_url          TEXT,
    openai_base_url   TEXT,
    auth_type         TEXT NOT NULL,
    auth_api_key      TEXT,
    auth_bearer       TEXT,
    auth_access_token TEXT,
    auth_refresh_token TEXT,
    auth_expires_at_ms INTEGER,
    created_at        INTEGER NOT NULL DEFAULT (CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)),
    updated_at        INTEGER NOT NULL DEFAULT (CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
);

CREATE TABLE IF NOT EXISTS routing_rules (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    priority   INTEGER NOT NULL DEFAULT 0,
    provider   TEXT NOT NULL,
    model_glob TEXT NOT NULL,
    strategy   TEXT NOT NULL DEFAULT 'failover',
    fallback   TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL DEFAULT (CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
);

CREATE INDEX IF NOT EXISTS idx_routing_rules_priority ON routing_rules(priority);

CREATE TABLE IF NOT EXISTS quota_rules (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    provider          TEXT NOT NULL,
    window            TEXT NOT NULL,
    max_requests      INTEGER,
    max_input_tokens  INTEGER,
    max_output_tokens INTEGER,
    warn_pct          INTEGER NOT NULL DEFAULT 80
);
"#;

const MIGRATION_V4: &str = r#"
ALTER TABLE providers ADD COLUMN reasoning_effort TEXT;
"#;

const MIGRATION_V5: &str = r#"
ALTER TABLE providers ADD COLUMN thinking_mode TEXT NOT NULL DEFAULT 'split_only';
"#;

const MIGRATION_V6: &str = r#"
ALTER TABLE providers ADD COLUMN max_concurrent INTEGER;
"#;

const MIGRATION_V7: &str = r#"
ALTER TABLE providers ADD COLUMN sanitize_empty_tools INTEGER NOT NULL DEFAULT 0;
"#;

const MIGRATION_V8: &str = r#"
ALTER TABLE providers ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
"#;

const MIGRATION_V9: &str = r#"
ALTER TABLE providers ADD COLUMN anthropic_base_url TEXT;

UPDATE providers
   SET anthropic_base_url = base_url
 WHERE kind IN ('anthropic','minimax','zai','kimi')
   AND base_url IS NOT NULL AND base_url <> '';

UPDATE providers
   SET openai_base_url = base_url
 WHERE kind IN ('deepseek','openai','codex')
   AND base_url IS NOT NULL AND base_url <> ''
   AND (openai_base_url IS NULL OR openai_base_url = '');
"#;

// V9's backfill only covers rows that had a non-empty legacy `base_url`.
// Some historical rows (e.g. a prod `anthropic` row) had BOTH `base_url`
// and `openai_base_url` empty — they relied on the now-deleted
// per-provider `DEFAULT_BASE_URL` runtime fallback. After V9 those rows
// are left with zero URLs, and `build_leaf` rejects a provider with no
// endpoint configured. V10 backfills the per-kind default endpoint(s) for
// any row still stranded with zero URLs, one UPDATE per kind, gated so it
// never overwrites a row that already has at least one URL. Defaults must
// stay in lockstep with `adapters::providers::upstream::default_urls`.
const MIGRATION_V10: &str = r#"
UPDATE providers
   SET anthropic_base_url = 'https://api.anthropic.com'
 WHERE kind = 'anthropic'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET anthropic_base_url = 'https://api.minimaxi.com/anthropic',
       openai_base_url = 'https://api.minimaxi.com/v1'
 WHERE kind = 'minimax'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET anthropic_base_url = 'https://api.z.ai/api/anthropic',
       openai_base_url = 'https://api.z.ai/api/paas/v4'
 WHERE kind = 'zai'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET openai_base_url = 'https://api.deepseek.com/v1'
 WHERE kind = 'deepseek'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET openai_base_url = 'https://api.openai.com/v1'
 WHERE kind = 'openai'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET anthropic_base_url = 'https://api.moonshot.ai/anthropic',
       openai_base_url = 'https://api.moonshot.ai/v1'
 WHERE kind = 'kimi'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';

UPDATE providers
   SET openai_base_url = 'https://chatgpt.com/backend-api/codex'
 WHERE kind = 'codex'
   AND COALESCE(anthropic_base_url, '') = ''
   AND COALESCE(openai_base_url, '') = '';
"#;

// Per-provider wire-format policy. 'both' preserves today's behavior: the
// client's format decides, and a request only gets translated when the
// provider can't serve it natively. 'anthropic' / 'openai' pin every client
// onto one endpoint. See `config::FormatMode`.
const MIGRATION_V11: &str = r#"
ALTER TABLE providers ADD COLUMN format_mode TEXT NOT NULL DEFAULT 'both';
"#;

// Per-provider thinking level. `unset` means the proxy injects nothing and the
// upstream default applies, which is what every pre-V12 row did. The backfill
// moves the retired `reasoning_effort` values across; that column is left in
// place and no longer read, the same way V9 retired `base_url`.
const MIGRATION_V12: &str = r#"
ALTER TABLE providers ADD COLUMN thinking_level TEXT NOT NULL DEFAULT 'unset';
ALTER TABLE providers ADD COLUMN thinking_force INTEGER NOT NULL DEFAULT 0;

UPDATE providers
   SET thinking_level = reasoning_effort
 WHERE kind = 'anthropic'
   AND COALESCE(reasoning_effort, '') <> '';

UPDATE providers
   SET thinking_level = CASE reasoning_effort
        WHEN 'none' THEN 'off'
        ELSE reasoning_effort
       END
 WHERE kind = 'codex'
   AND COALESCE(reasoning_effort, '') <> '';
"#;

// Per-model wire-format overrides (historical: V18 folds them into each model
// target's `format` and drops the `providers` table).
const MIGRATION_V13: &str = r#"
ALTER TABLE providers ADD COLUMN model_formats TEXT;
"#;

// Three-state participation replaces the `enabled` boolean: a provider can now
// be watched for account usage without being routed to. The backfill carries
// the old flag across; `enabled` is left in place and written as a derived
// value so rolling back to a pre-V14 binary still sees disabled providers as
// disabled, the same way V9 retired `base_url`.
const MIGRATION_V14: &str = r#"
ALTER TABLE providers ADD COLUMN mode TEXT NOT NULL DEFAULT 'enabled';

UPDATE providers SET mode = 'disabled' WHERE enabled = 0;
"#;

/// The model actually sent upstream, when it differs from the requested one
/// (aliases, `provider/model` namespaces).
const MIGRATION_V15: &str = r#"
ALTER TABLE requests ADD COLUMN upstream_model TEXT;
"#;

/// Model aliases: `targets` is a JSON array of `{provider, model}`.
const MIGRATION_V16: &str = r#"
CREATE TABLE IF NOT EXISTS model_aliases (
    position INTEGER NOT NULL,
    name     TEXT NOT NULL UNIQUE,
    strategy TEXT NOT NULL DEFAULT 'failover',
    targets  TEXT NOT NULL
);
"#;

/// The credential and model lists that replace `providers`, `routing_rules`
/// and `model_aliases`. `targets` is a JSON array of `ModelTarget`. This only
/// creates the tables: filling them from the legacy tables needs Rust, so
/// `ensure_current` runs `legacy_migration::migrate_legacy_model_list` right
/// after. The legacy tables are not dropped here; the config switches over to
/// the new tables later and drops them then.
const MIGRATION_V17: &str = r#"
CREATE TABLE IF NOT EXISTS credentials (
    position             INTEGER NOT NULL,
    name                 TEXT NOT NULL UNIQUE,
    kind                 TEXT NOT NULL,
    mode                 TEXT NOT NULL DEFAULT 'enabled',
    base_url             TEXT,
    openai_base_url      TEXT,
    format_mode          TEXT NOT NULL DEFAULT 'both',
    thinking_mode        TEXT NOT NULL DEFAULT 'split_only',
    max_concurrent       INTEGER,
    sanitize_empty_tools INTEGER NOT NULL DEFAULT 0,
    auth_type            TEXT NOT NULL,
    auth_api_key         TEXT,
    auth_bearer          TEXT,
    auth_access_token    TEXT,
    auth_refresh_token   TEXT,
    auth_expires_at_ms   INTEGER
);

CREATE TABLE IF NOT EXISTS models (
    position INTEGER NOT NULL,
    name     TEXT NOT NULL UNIQUE,
    strategy TEXT NOT NULL DEFAULT 'failover',
    targets  TEXT NOT NULL
);
"#;

/// Config moves to `credentials` + `models` for good. `ensure_version` re-runs
/// the legacy copy first (a V17 binary still wrote config to the legacy
/// tables), then runs this, all in one transaction. `IF EXISTS` keeps a
/// database whose legacy tables are already gone a no-op.
const MIGRATION_V18: &str = r#"
DROP TABLE IF EXISTS providers;
DROP TABLE IF EXISTS routing_rules;
DROP TABLE IF EXISTS model_aliases;
"#;

/// Settings for the muse.ai video bridge (tokens, job timeout). Kept out of
/// `settings`, which `DbConfigRepository::save` rewrites wholesale.
const MIGRATION_V19: &str = r#"
CREATE TABLE IF NOT EXISTS muse_bridge (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

pub fn ensure_current(conn: &Connection) -> Result<(), Error> {
    ensure_version(conn, i32::MAX)
}

/// Like [`ensure_current`] but stops after `max_version`. Lets tests build a
/// database as an older release left it, then run the remaining migrations.
pub fn ensure_version(conn: &Connection, max_version: i32) -> Result<(), Error> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // WAL mode is safe with NORMAL — much faster writes without risking corruption.
    // The DB file may lose the last few transactions on power loss, but WAL itself
    // is durable and the proxy's request log is not mission-critical data.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // Wait up to 5 seconds if the DB is locked by another writer instead of
    // failing immediately with SQLITE_BUSY. Critical under high concurrency.
    conn.pragma_update(None, "busy_timeout", 5000)?;

    let mut current: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (target, sql) in MIGRATIONS {
        if *target > current && *target <= max_version {
            if *target == 18 {
                let tx = conn.unchecked_transaction()?;
                copy_legacy_model_list(&tx)
                    .map_err(|e| Error::ToSqlConversionFailure(Box::new(e)))?;
                tx.execute_batch(sql)?;
                tx.pragma_update(None, "user_version", target)?;
                tx.commit()?;
                current = *target;
                continue;
            }
            conn.execute_batch(sql)?;
            if *target == 17 {
                // The version is set only after the copy succeeds, so a failed
                // copy is retried on the next start.
                migrate_legacy_model_list(conn)
                    .map_err(|e| Error::ToSqlConversionFailure(Box::new(e)))?;
            }
            conn.pragma_update(None, "user_version", target)?;
            current = *target;
        }
    }
    Ok(())
}

/// Apply read-performance PRAGMAs to a read-only connection.
/// WAL mode allows concurrent reads while another connection is writing.
pub fn configure_readonly(conn: &Connection) -> Result<(), Error> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_in_memory() -> Connection {
        Connection::open_in_memory().expect("open in-memory db")
    }

    #[test]
    fn fresh_db_has_required_tables_after_migrate() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();

        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();

        assert!(tables.contains(&"users".into()));
        assert!(tables.contains(&"api_keys".into()));
        assert!(tables.contains(&"requests".into()));
    }

    #[test]
    fn fresh_db_has_local_user() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE external_id = 'local'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn v2_adds_translation_direction_column() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(requests)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(cols.contains(&"translation_direction".into()));
    }

    #[test]
    fn migrate_is_idempotent() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        ensure_current(&conn).unwrap();
        ensure_current(&conn).unwrap();
        let user_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            user_count, 1,
            "rerunning migrations must not duplicate seed rows"
        );
    }

    #[test]
    fn v3_creates_config_tables() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(tables.contains(&"settings".into()));
        assert!(tables.contains(&"providers".into()));
        assert!(tables.contains(&"routing_rules".into()));
        assert!(tables.contains(&"quota_rules".into()));
    }

    #[test]
    fn v3_is_idempotent() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        ensure_current(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "no seed data in settings");
    }

    #[test]
    fn v4_adds_provider_reasoning_effort_column() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(providers)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(cols.contains(&"reasoning_effort".into()));
    }

    #[test]
    fn v5_adds_provider_thinking_mode_column() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(providers)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(cols.contains(&"thinking_mode".into()));
    }

    #[test]
    fn v11_adds_provider_format_mode_column_defaulting_to_both() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        conn.execute(
            "INSERT INTO providers (name, kind, base_url, auth_type) VALUES ('mm','minimax','',  'bearer')",
            [],
        )
        .unwrap();
        let mode: String = conn
            .query_row(
                "SELECT format_mode FROM providers WHERE name='mm'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mode, "both");
    }

    #[test]
    fn v13_adds_provider_model_formats_column_defaulting_to_null() {
        let conn = open_in_memory();

        // Bring the schema up to V12 only, then seed a row the way a
        // pre-existing database would have it: no `model_formats` column at
        // all.
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 12) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }
        conn.execute(
            "INSERT INTO providers (name, kind, base_url, auth_type) VALUES ('og', 'opencode_go', '', 'bearer')",
            [],
        )
        .unwrap();

        // Now apply V13 against the pre-existing row.
        conn.execute_batch(MIGRATION_V13).unwrap();

        let model_formats: Option<String> = conn
            .query_row(
                "SELECT model_formats FROM providers WHERE name = 'og'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(model_formats, None, "pre-existing rows stay NULL");
    }

    #[test]
    fn v7_adds_provider_sanitize_empty_tools_column() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('providers')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(cols.contains(&"sanitize_empty_tools".into()));
    }

    #[test]
    fn migration_adds_anthropic_base_url_and_backfills_by_kind() {
        let conn = open_in_memory();

        // Bring the schema up to V8 only (pre-V9 state), so we can seed rows
        // the way older code stored them: URL in `base_url`, nothing yet in
        // `anthropic_base_url`.
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 8) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        conn.execute_batch(
            "INSERT INTO providers (name, kind, base_url, openai_base_url, auth_type) VALUES
               ('mm','minimax','https://api.minimax.io/anthropic','https://api.minimax.io/v1','bearer'),
               ('ds','deepseek','https://api.deepseek.com',NULL,'bearer'),
               ('an','anthropic','https://api.anthropic.com',NULL,'anthropic_oauth');",
        )
        .unwrap();

        // Now apply V9 alone against the pre-existing rows and assert the backfill.
        conn.execute_batch(MIGRATION_V9).unwrap();

        let anthropic_of = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT anthropic_base_url FROM providers WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        let openai_of = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT openai_base_url FROM providers WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };

        assert_eq!(
            anthropic_of("mm").as_deref(),
            Some("https://api.minimax.io/anthropic")
        );
        assert_eq!(
            openai_of("mm").as_deref(),
            Some("https://api.minimax.io/v1")
        );
        assert_eq!(
            anthropic_of("an").as_deref(),
            Some("https://api.anthropic.com")
        );
        assert_eq!(openai_of("ds").as_deref(), Some("https://api.deepseek.com"));
        assert_eq!(anthropic_of("ds"), None);
    }

    #[test]
    fn v10_backfills_default_urls_for_stranded_rows_only() {
        let conn = open_in_memory();

        // Bring the schema up to V8 only, then seed the exact stranded shape
        // production has: an `anthropic` row with BOTH `base_url` and
        // `openai_base_url` empty, because it used to rely on the (now
        // deleted) per-provider DEFAULT_BASE_URL runtime fallback. Also seed
        // a `deepseek` row that already has a custom openai_base_url, to
        // prove V10 leaves rows with an existing URL untouched.
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 8) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        conn.execute_batch(
            "INSERT INTO providers (name, kind, base_url, openai_base_url, auth_type) VALUES
               ('an','anthropic','','','anthropic_oauth'),
               ('ds','deepseek','','https://custom.deepseek.example/v1','bearer');",
        )
        .unwrap();

        // Run every remaining migration (V9 + V10) to reach current.
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > 8 && *v <= 17) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        let anthropic_of = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT anthropic_base_url FROM providers WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        let openai_of = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT openai_base_url FROM providers WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };

        // Stranded anthropic row gets the per-kind default backfilled, so
        // `build_leaf`'s "at least one URL" validity check holds.
        assert_eq!(
            anthropic_of("an").as_deref(),
            Some("https://api.anthropic.com")
        );
        let an_has_url = anthropic_of("an").as_deref().is_some_and(|s| !s.is_empty())
            || openai_of("an").as_deref().is_some_and(|s| !s.is_empty());
        assert!(an_has_url, "anthropic row must have at least one URL");

        // deepseek row already had an openai_base_url — V10 must not touch it.
        assert_eq!(
            openai_of("ds").as_deref(),
            Some("https://custom.deepseek.example/v1")
        );
    }

    #[test]
    fn v12_adds_thinking_columns_and_backfills_reasoning_effort() {
        let conn = open_in_memory();

        // Bring the schema up to V11 only, then seed rows the way a
        // pre-existing database would have them: `reasoning_effort` set,
        // nothing yet in `thinking_level`.
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 11) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        conn.execute(
            "INSERT INTO providers (name, kind, base_url, auth_type, reasoning_effort)
             VALUES ('anth','anthropic','','bearer','xhigh')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (name, kind, base_url, auth_type, reasoning_effort)
             VALUES ('cdx','codex','','bearer','none')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (name, kind, base_url, auth_type) VALUES ('zai','zai','','bearer')",
            [],
        )
        .unwrap();

        // Now apply V12 alone against the pre-existing rows.
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > 11 && *v <= 17) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        let level = |name: &str| -> String {
            conn.query_row(
                "SELECT thinking_level FROM providers WHERE name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            level("anth"),
            "xhigh",
            "anthropic effort carries over verbatim"
        );
        assert_eq!(level("cdx"), "off", "codex 'none' becomes 'off'");
        assert_eq!(level("zai"), "unset", "a row without an effort stays unset");

        let force: i64 = conn
            .query_row(
                "SELECT thinking_force FROM providers WHERE name='anth'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            force, 0,
            "force defaults off so existing behaviour is preserved"
        );
    }

    #[test]
    fn v16_creates_model_aliases() {
        let conn = open_in_memory();
        ensure_version(&conn, 17).unwrap();
        conn.execute(
            "INSERT INTO model_aliases (position, name, strategy, targets) VALUES (0, 'smart', 'failover', '[]')",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO model_aliases (position, name, strategy, targets) VALUES (1, 'smart', 'failover', '[]')",
            [],
        );
        assert!(dup.is_err(), "alias names are unique");
    }

    #[test]
    fn v18_drops_the_legacy_config_tables() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for legacy in ["providers", "routing_rules", "model_aliases"] {
            assert!(!tables.contains(&legacy.to_string()), "{legacy} dropped");
        }
        for kept in [
            "credentials",
            "models",
            "quota_rules",
            "settings",
            "requests",
        ] {
            assert!(tables.contains(&kept.to_string()), "{kept} kept");
        }
    }

    #[test]
    fn v15_adds_upstream_model() {
        let conn = open_in_memory();
        ensure_current(&conn).unwrap();
        conn.execute(
            "INSERT INTO requests (id, user_id, provider, model, status, started_at, upstream_model)
             VALUES ('r', 1, 'p', 'm', 'started', 1, 'u')",
            [],
        )
        .unwrap();
        let v: String = conn
            .query_row("SELECT upstream_model FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "u");
    }

    #[test]
    fn v14_backfills_mode_from_the_enabled_flag() {
        let conn = open_in_memory();

        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 13) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }
        conn.execute(
            "INSERT INTO providers (name, kind, auth_type, enabled) VALUES ('on','zai','bearer',1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (name, kind, auth_type, enabled) VALUES ('off','zai','bearer',0)",
            [],
        )
        .unwrap();

        for (target, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > 13 && *v <= 17) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", target).unwrap();
        }

        let mode = |name: &str| -> String {
            conn.query_row("SELECT mode FROM providers WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(mode("on"), "enabled");
        assert_eq!(
            mode("off"),
            "disabled",
            "a provider disabled before the upgrade must not come back enabled"
        );
    }
}
