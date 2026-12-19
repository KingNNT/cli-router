//! OpenCode's SQLite database, read-only, one row per assistant message.
//! See `.claude/rules/data-shape.md` for the invariants the query keeps.

use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::{Connection, params};

use crate::adapters::gateways::sqlite::query_builder::OpenCodeSchema;
use crate::application::dto::{CollectedRow, SourceKind};
use crate::application::ports::{UsageSource, sort_rows};
use shared::adapters::AdapterError;
use shared::adapters::gateways::sqlite::open_readonly;
use shared::application::errors::ApplicationError;
use shared::domain::value_objects::{ModelId, TokenBreakdown, TokenCount};

enum Db {
    /// Opened read-only on each read; a missing file means no OpenCode.
    Path(PathBuf),
    Open(Mutex<Connection>),
}

pub struct OpenCodeUsageSource {
    db: Db,
}

impl OpenCodeUsageSource {
    /// Reads `path` (normally `~/.local/share/opencode/opencode.db`).
    pub fn new(path: PathBuf) -> Self {
        Self { db: Db::Path(path) }
    }

    /// Reads an already-open connection (tests).
    pub fn with_connection(conn: Connection) -> Self {
        Self {
            db: Db::Open(Mutex::new(conn)),
        }
    }
}

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
}

fn read(conn: &Connection, since_ms: i64) -> Result<Vec<CollectedRow>, AdapterError> {
    let schema = OpenCodeSchema::detect(conn)?;
    if !table_exists(conn, schema.message_table())? {
        return Ok(Vec::new());
    }
    // `$.time.created` is epoch ms; every token path is COALESCEd because
    // older rows lack some keys.
    let sql = format!(
        "SELECT m.id, m.session_id, COALESCE(s.directory, ''), {model}, \
                COALESCE({provider}, ''), \
                json_extract(m.data, '$.time.created'), \
                COALESCE(json_extract(m.data, '$.tokens.input'), 0), \
                COALESCE(json_extract(m.data, '$.tokens.output'), 0), \
                COALESCE(json_extract(m.data, '$.tokens.reasoning'), 0), \
                COALESCE(json_extract(m.data, '$.tokens.cache.read'), 0), \
                COALESCE(json_extract(m.data, '$.tokens.cache.write'), 0), \
                json_extract(m.data, '$.cost') \
         {from} \
         WHERE {role} AND json_extract(m.data, '$.time.created') >= ?1",
        model = schema.model_expr(),
        provider = schema.provider_expr(),
        from = schema.from_clause(),
        role = schema.role_predicate(),
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![since_ms])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let model: Option<String> = r.get(3)?;
        let Some(model) = model.and_then(|m| ModelId::new(m).ok()) else {
            continue; // an assistant row without a model has nothing to price
        };
        let Some(at) = r.get::<_, Option<i64>>(5)? else {
            continue;
        };
        let n = |i: usize| -> rusqlite::Result<TokenCount> {
            Ok(TokenCount::from_i64(r.get::<_, i64>(i)?))
        };
        out.push(CollectedRow {
            source: SourceKind::OpenCode,
            source_message_id: r.get(0)?,
            session_id: r.get(1)?,
            project: r.get(2)?,
            model,
            provider: r.get(4)?,
            occurred_at_ms: at,
            tokens: TokenBreakdown {
                input: n(6)?,
                output: n(7)?,
                reasoning: n(8)?,
                cache_read: n(9)?,
                cache_write: n(10)?,
            },
            source_cost_usd: r
                .get::<_, Option<f64>>(11)?
                .filter(|c| c.is_finite() && *c >= 0.0),
        });
    }
    Ok(out)
}

impl UsageSource for OpenCodeUsageSource {
    fn kind(&self) -> SourceKind {
        SourceKind::OpenCode
    }

    fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError> {
        let mut rows = match &self.db {
            Db::Path(path) => {
                if !path.exists() {
                    return Ok(Vec::new());
                }
                read(&open_readonly(path)?, since_ms)?
            }
            Db::Open(conn) => read(&conn.lock().expect("opencode db poisoned"), since_ms)?,
        };
        sort_rows(&mut rows);
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(sql: &str) -> OpenCodeUsageSource {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(sql).unwrap();
        OpenCodeUsageSource::with_connection(conn)
    }

    fn v1() -> OpenCodeUsageSource {
        seeded(include_str!("../../../../tests/fixtures/seed_v1.sql"))
    }

    fn v2() -> OpenCodeUsageSource {
        seeded(include_str!("../../../../tests/fixtures/seed_v2.sql"))
    }

    #[test]
    fn opencode_v1_and_v2_rows_carry_message_ids() {
        for src in [v1(), v2()] {
            let rows = src.rows_since(0).unwrap();
            let ids: Vec<_> = rows.iter().map(|r| r.source_message_id.as_str()).collect();
            assert_eq!(ids, ["m3", "m1", "m2"], "assistant rows only, oldest first");
            let m1 = &rows[1];
            assert_eq!(m1.session_id, "s1");
            assert_eq!(m1.project, "/work/alpha");
            assert_eq!(m1.model.as_str(), "anthropic/claude-opus-4-7");
            assert_eq!(m1.provider, "anthropic");
            assert_eq!(m1.occurred_at_ms, 1_777_622_400_000);
            assert_eq!(m1.tokens.input.value(), 1000);
            assert_eq!(m1.tokens.output.value(), 500);
            assert_eq!(m1.tokens.cache_read.value(), 200);
            assert_eq!(m1.tokens.cache_write.value(), 100);
            assert_eq!(m1.source_cost_usd, Some(0.75));
        }
    }

    #[test]
    fn rows_since_excludes_older_rows() {
        let rows = v2().rows_since(1_777_622_400_000).unwrap();
        let ids: Vec<_> = rows.iter().map(|r| r.source_message_id.as_str()).collect();
        assert_eq!(ids, ["m1", "m2"]);
    }

    #[test]
    fn opencode_without_tables_is_empty() {
        let src = OpenCodeUsageSource::with_connection(Connection::open_in_memory().unwrap());
        assert!(src.rows_since(0).unwrap().is_empty());
        let missing = std::env::temp_dir().join("collector-no-opencode.db");
        assert!(
            OpenCodeUsageSource::new(missing)
                .rows_since(0)
                .unwrap()
                .is_empty()
        );
    }
}
