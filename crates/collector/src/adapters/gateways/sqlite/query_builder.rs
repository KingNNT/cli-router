use rusqlite::Connection;

/// OpenCode database layout. Token, cost and `$.time.created` paths inside
/// `data` are identical across versions; tables, role and model keys differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenCodeSchema {
    /// `message` + `session` tables; role, model and provider are flat keys
    /// in `message.data` (`$.role`, `$.modelID`, `$.providerID`).
    V1,
    /// `session_message` + `session_v2` tables; role is the `type` column,
    /// model and provider are nested (`$.model.id`, `$.model.providerID`).
    V2,
}

impl OpenCodeSchema {
    /// V2 wins when its table exists; anything else is treated as V1.
    pub fn detect(conn: &Connection) -> rusqlite::Result<Self> {
        let has_v2: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master \
             WHERE type = 'table' AND name = 'session_message')",
            [],
            |r| r.get(0),
        )?;
        Ok(if has_v2 { Self::V2 } else { Self::V1 })
    }

    /// `FROM` clause aliasing messages as `m` and sessions as `s`.
    pub fn from_clause(self) -> &'static str {
        match self {
            Self::V1 => "FROM message m LEFT JOIN session s ON m.session_id = s.id",
            Self::V2 => "FROM session_message m LEFT JOIN session_v2 s ON m.session_id = s.id",
        }
    }

    /// Always-on assistant-role predicate — see `.claude/rules/data-shape.md`.
    pub fn role_predicate(self) -> &'static str {
        match self {
            Self::V1 => "json_extract(m.data, '$.role') = 'assistant'",
            Self::V2 => "m.type = 'assistant'",
        }
    }

    pub fn model_expr(self) -> &'static str {
        match self {
            Self::V1 => "json_extract(m.data, '$.modelID')",
            Self::V2 => "json_extract(m.data, '$.model.id')",
        }
    }

    /// The message table this layout keeps assistant rows in.
    pub fn message_table(self) -> &'static str {
        match self {
            Self::V1 => "message",
            Self::V2 => "session_message",
        }
    }

    pub fn provider_expr(self) -> &'static str {
        match self {
            Self::V1 => "json_extract(m.data, '$.providerID')",
            Self::V2 => "json_extract(m.data, '$.model.providerID')",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_uses_type_column_and_nested_model_keys() {
        let v2 = OpenCodeSchema::V2;
        assert_eq!(v2.role_predicate(), "m.type = 'assistant'");
        assert!(v2.model_expr().contains("$.model.id"));
        assert!(v2.provider_expr().contains("$.model.providerID"));
        assert!(OpenCodeSchema::V1.role_predicate().contains("$.role"));
    }

    #[test]
    fn detect_distinguishes_v1_and_v2() {
        let v1 = Connection::open_in_memory().unwrap();
        v1.execute_batch("CREATE TABLE message (id TEXT);").unwrap();
        assert_eq!(OpenCodeSchema::detect(&v1).unwrap(), OpenCodeSchema::V1);

        let v2 = Connection::open_in_memory().unwrap();
        v2.execute_batch("CREATE TABLE session_message (id TEXT);")
            .unwrap();
        assert_eq!(OpenCodeSchema::detect(&v2).unwrap(), OpenCodeSchema::V2);
    }
}
