//! V17: the `providers` + `routing_rules` + `model_aliases` tables are copied
//! into `credentials` + `models` without losing any key or OAuth token.
//! V18: the copy is re-run and the legacy tables are dropped.

use proxy::adapters::storage::db_config::load_model_list;
use proxy::adapters::storage::legacy_migration::migrate_legacy_model_list;
use proxy::adapters::storage::{ensure_current, ensure_version};
use proxy::config::{ProviderMode, WireFormat, validate_model_list};
use rusqlite::Connection;

const AUTH_COLUMNS: &str = "auth_type, auth_api_key, auth_bearer, auth_access_token, \
                            auth_refresh_token, auth_expires_at_ms";

/// A database as the V16 release left it, shaped like production: three
/// Anthropic OAuth accounts parked in `monitor`/`disabled`, bearer providers,
/// Codex auto-auth, an `opencode_go` with `model_formats`, and one routing rule.
fn prod_shaped_v16() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    ensure_version(&conn, 16).unwrap();
    conn.execute_batch(
        r#"
        INSERT INTO providers (name, kind, mode, enabled, anthropic_base_url, openai_base_url,
            auth_type, auth_access_token, auth_refresh_token, auth_expires_at_ms)
        VALUES
          ('anthropic-main', 'anthropic', 'monitor',  1, 'https://api.anthropic.com', NULL,
           'anthropic_oauth', 'at-main', 'rt-main', 1900000000001),
          ('anthropic-b',    'anthropic', 'disabled', 0, 'https://api.anthropic.com', NULL,
           'anthropic_oauth', 'at-b', 'rt-b', 1900000000002),
          ('anthropic-c',    'anthropic', 'disabled', 0, 'https://api.anthropic.com', NULL,
           'anthropic_oauth', 'at-c', 'rt-c', 1900000000003);

        INSERT INTO providers (name, kind, mode, anthropic_base_url, openai_base_url,
            auth_type, auth_bearer, max_concurrent, thinking_mode, thinking_level, thinking_force,
            format_mode)
        VALUES
          ('zai',      'zai',      'enabled', 'https://api.z.ai/api/anthropic',
           'https://api.z.ai/api/paas/v4', 'bearer', 'zai-key', 8, 'split_only', 'high', 1, 'both'),
          ('deepseek', 'deepseek', 'enabled', NULL, 'https://api.deepseek.com/v1',
           'bearer', 'ds-key', NULL, 'split_only', 'max', 0, 'both'),
          ('minimax',  'minimax',  'enabled', 'https://api.minimaxi.com/anthropic',
           'https://api.minimaxi.com/v1', 'bearer', 'mm-key', NULL, 'strip_all', 'unset', 0,
           'anthropic');

        INSERT INTO providers (name, kind, mode, openai_base_url, auth_type)
        VALUES ('codex', 'codex', 'enabled', 'https://chatgpt.com/backend-api/codex', 'codex_auto');

        INSERT INTO providers (name, kind, mode, anthropic_base_url, openai_base_url, auth_type,
            auth_api_key, model_formats)
        VALUES ('opencode_go', 'opencode_go', 'enabled', 'https://opencode.ai/zen/go',
                'https://opencode.ai/zen/go/v1', 'api_key', 'og-key',
                'minimax-*=anthropic,grok-4.5=responses');

        INSERT INTO routing_rules (priority, provider, model_glob, strategy, fallback)
        VALUES (0, 'deepseek', 'deepseek', 'failover', '');

        INSERT INTO quota_rules (provider, window, max_requests) VALUES ('zai', 'rolling:1h', 100);

        INSERT INTO requests (id, user_id, provider, model, status, started_at)
        VALUES ('r1', 1, 'zai', 'glm-5', 'completed', 1),
               ('r2', 1, 'deepseek', 'deepseek', 'completed', 2);
        "#,
    )
    .unwrap();
    conn
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn auth_rows(conn: &Connection, table: &str) -> Vec<(String, Vec<Option<String>>)> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name, {AUTH_COLUMNS} FROM {table} ORDER BY name"
        ))
        .unwrap();
    stmt.query_map([], |row| {
        let name: String = row.get(0)?;
        let cols = (1..=6)
            .map(|i| row.get::<_, rusqlite::types::Value>(i).map(render))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((name, cols))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn render(v: rusqlite::types::Value) -> Option<String> {
    use rusqlite::types::Value::*;
    match v {
        Null => None,
        Integer(i) => Some(i.to_string()),
        Text(s) => Some(s),
        other => Some(format!("{other:?}")),
    }
}

#[test]
fn migration_keeps_prod_shaped_config() {
    let conn = prod_shaped_v16();
    let requests_before = count(&conn, "requests");
    let providers_before = auth_rows(&conn, "providers");

    ensure_current(&conn).unwrap();

    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 19);
    for legacy in ["providers", "routing_rules", "model_aliases"] {
        assert!(!table_exists(&conn, legacy), "{legacy} dropped");
    }

    let (credentials, models) = load_model_list(&conn).unwrap();
    let names: Vec<&str> = credentials.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "anthropic-main",
            "anthropic-b",
            "anthropic-c",
            "zai",
            "deepseek",
            "minimax",
            "codex",
            "opencode_go"
        ],
        "same names in provider id order"
    );

    assert_eq!(
        auth_rows(&conn, "credentials"),
        providers_before,
        "every auth_* value survives byte for byte"
    );

    let by_name = |n: &str| credentials.iter().find(|c| c.name == n).unwrap();
    assert_eq!(by_name("anthropic-main").mode, ProviderMode::Monitor);
    assert_eq!(by_name("anthropic-b").mode, ProviderMode::Disabled);
    assert_eq!(by_name("zai").max_concurrent, Some(8));
    assert_eq!(
        by_name("minimax").thinking_mode,
        proxy::config::ThinkingMode::StripAll
    );
    assert_eq!(
        by_name("minimax").format_mode,
        proxy::config::FormatMode::Anthropic
    );

    let model_names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        model_names,
        ["deepseek", "minimax-*", "grok-4.5"],
        "the rule, then opencode_go's format models (it has no plain rule)"
    );
    let deepseek = &models[0];
    assert_eq!(deepseek.targets.len(), 1);
    assert_eq!(deepseek.targets[0].credential, "deepseek");
    assert_eq!(deepseek.targets[0].model, "*");
    assert_eq!(
        deepseek.targets[0].thinking_level,
        proxy::config::ThinkingLevel::Max,
        "the provider's old thinking level moved to its target"
    );
    assert_eq!(models[1].targets[0].credential, "opencode_go");
    assert_eq!(models[1].targets[0].format, Some(WireFormat::Anthropic));
    assert_eq!(models[2].targets[0].format, Some(WireFormat::Responses));

    validate_model_list(&credentials, &models).expect("migrated lists pass validation");

    assert_eq!(count(&conn, "requests"), requests_before, "requests intact");
    assert_eq!(count(&conn, "quota_rules"), 1, "quota rules intact");
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap()
        > 0
}

#[test]
fn v17_leaves_legacy_tables_in_place() {
    let conn = prod_shaped_v16();
    ensure_version(&conn, 17).unwrap();
    assert_eq!(count(&conn, "providers"), 8);
    assert_eq!(count(&conn, "routing_rules"), 1);
}

#[test]
fn v18_recopies_legacy_edits_made_after_v17_then_drops_the_tables() {
    let conn = prod_shaped_v16();
    ensure_version(&conn, 17).unwrap();
    // A V17 binary still wrote config to the legacy tables.
    conn.execute_batch(
        "UPDATE providers SET auth_bearer = 'rotated' WHERE name = 'zai';
         INSERT INTO model_aliases (position, name, strategy, targets)
         VALUES (0, 'smart', 'failover', '[{\"provider\":\"zai\",\"model\":\"glm-5\"}]');",
    )
    .unwrap();
    let providers_before = auth_rows(&conn, "providers");

    ensure_current(&conn).unwrap();

    assert_eq!(auth_rows(&conn, "credentials"), providers_before);
    let (credentials, models) = load_model_list(&conn).unwrap();
    assert_eq!(models[0].name, "smart");
    validate_model_list(&credentials, &models).expect("migrated lists pass validation");
    for legacy in ["providers", "routing_rules", "model_aliases"] {
        assert!(!table_exists(&conn, legacy), "{legacy} dropped");
    }
    assert_eq!(count(&conn, "requests"), 2, "requests intact");
}

#[test]
fn v18_fails_closed_on_malformed_alias_targets() {
    let conn = prod_shaped_v16();
    ensure_version(&conn, 17).unwrap();
    conn.execute_batch(
        "INSERT INTO model_aliases (position, name, strategy, targets)
         VALUES (0, 'smart', 'failover', 'not json');",
    )
    .unwrap();

    assert!(ensure_current(&conn).is_err(), "V18 must refuse bad data");

    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 17, "failed V18 leaves the version untouched");
    assert!(table_exists(&conn, "providers"), "legacy tables kept");
    assert_eq!(count(&conn, "providers"), 8);
}

#[test]
fn v18_is_a_noop_once_the_legacy_tables_are_gone() {
    let conn = prod_shaped_v16();
    ensure_current(&conn).unwrap();
    let before = format!("{:?}", load_model_list(&conn).unwrap());
    ensure_current(&conn).unwrap();
    migrate_legacy_model_list(&conn).unwrap();
    assert_eq!(format!("{:?}", load_model_list(&conn).unwrap()), before);
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 19);
}

#[test]
fn copy_is_rerunnable_and_picks_up_legacy_changes() {
    let conn = prod_shaped_v16();
    ensure_version(&conn, 17).unwrap();
    let first = load_model_list(&conn).unwrap();

    migrate_legacy_model_list(&conn).unwrap();
    let second = load_model_list(&conn).unwrap();
    assert_eq!(
        format!("{first:?}"),
        format!("{second:?}"),
        "re-running without changes gives the same lists"
    );

    conn.execute_batch(
        "INSERT INTO routing_rules (priority, provider, model_glob, strategy, fallback)
         VALUES (1, 'zai', 'glm-*', 'failover', 'deepseek');
         INSERT INTO model_aliases (position, name, strategy, targets)
         VALUES (0, 'smart', 'round_robin',
                 '[{\"provider\":\"zai\",\"model\":\"glm-5\"}]');
         UPDATE providers SET auth_bearer = 'rotated' WHERE name = 'zai';
         DELETE FROM providers WHERE name = 'anthropic-c';",
    )
    .unwrap();
    migrate_legacy_model_list(&conn).unwrap();

    let (credentials, models) = load_model_list(&conn).unwrap();
    assert_eq!(credentials.len(), 7, "a deleted provider disappears");
    let model_names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        model_names,
        ["smart", "deepseek", "glm-*", "minimax-*", "grok-4.5"]
    );
    let glm = models.iter().find(|m| m.name == "glm-*").unwrap();
    assert_eq!(glm.targets.len(), 2, "fallback becomes a second target");
    let zai = auth_rows(&conn, "credentials")
        .into_iter()
        .find(|(n, _)| n == "zai")
        .unwrap();
    assert_eq!(zai.1[2].as_deref(), Some("rotated"), "new key picked up");
}

#[test]
fn a_fresh_database_migrates_to_empty_lists() {
    let conn = Connection::open_in_memory().unwrap();
    ensure_current(&conn).unwrap();
    let (credentials, models) = load_model_list(&conn).unwrap();
    assert!(credentials.is_empty() && models.is_empty());
}

#[test]
fn a_disabled_provider_with_model_formats_still_migrates_to_a_valid_list() {
    let conn = prod_shaped_v16();
    conn.execute(
        "UPDATE providers SET mode = 'disabled', enabled = 0 WHERE name = 'opencode_go'",
        [],
    )
    .unwrap();
    ensure_current(&conn).unwrap();
    let (credentials, models) = load_model_list(&conn).unwrap();
    assert!(
        models
            .iter()
            .all(|m| m.targets[0].credential != "opencode_go"),
        "no model targets the disabled provider"
    );
    validate_model_list(&credentials, &models).expect("migrated lists pass validation");
}
