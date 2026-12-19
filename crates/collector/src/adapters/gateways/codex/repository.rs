use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::adapters::gateways::codex::parser::parse_rollout;
use crate::adapters::gateways::modified_ms;
use crate::application::dto::{CollectedRow, SourceKind};
use crate::application::ports::{UsageSource, sort_rows};
use shared::adapters::AdapterError;
use shared::application::errors::ApplicationError;

pub fn default_sessions_root() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".codex").join("sessions")
}

/// Reads Codex CLI rollout files under `root` (`YYYY/MM/DD/rollout-*.jsonl`).
pub struct CodexUsageSource {
    root: PathBuf,
}

impl CodexUsageSource {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

/// Codex nests sessions as `YYYY/MM/DD/rollout-*.jsonl`, so the walk recurses.
/// Files last modified before `since_ms` are skipped: they hold no newer rows.
fn visit_dir(dir: &Path, since_ms: i64, out: &mut Vec<CollectedRow>) -> Result<(), AdapterError> {
    for entry in std::fs::read_dir(dir).map_err(io_err)? {
        let entry = entry.map_err(io_err)?;
        let file_type = entry.file_type().map_err(io_err)?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            visit_dir(&path, since_ms, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("jsonl")
            && modified_ms(&path) >= since_ms
        {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let reader = BufReader::new(File::open(&path).map_err(io_err)?);
            parse_rollout(reader.lines().map_while(Result::ok), &stem, out);
        }
    }
    Ok(())
}

fn io_err(e: std::io::Error) -> AdapterError {
    AdapterError::DataMapping(format!("codex io: {}", e))
}

impl UsageSource for CodexUsageSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Codex
    }

    fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError> {
        let mut rows = Vec::new();
        if self.root.exists() {
            visit_dir(&self.root, since_ms, &mut rows).map_err(ApplicationError::from)?;
        }
        rows.retain(|r| r.occurred_at_ms >= since_ms);
        sort_rows(&mut rows);
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "collector-codex-test-{}-{}",
                std::process::id(),
                name
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn session(day: &str, model: &str, input: u64) -> Vec<String> {
        vec![
            format!(
                r#"{{"timestamp":"{day}T12:00:00.000Z","type":"session_meta","payload":{{"session_id":"s-{day}","cwd":"/proj"}}}}"#
            ),
            format!(
                r#"{{"timestamp":"{day}T12:00:01.000Z","type":"turn_context","payload":{{"turn_id":"t1","cwd":"/proj","model":"{model}"}}}}"#
            ),
            format!(
                r#"{{"timestamp":"{day}T12:00:02.000Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"total_tokens":{input}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":1,"total_tokens":{input}}}}}}}}}"#
            ),
        ]
    }

    fn write_session(root: &Path, day: &str, model: &str, input: u64) -> PathBuf {
        let dir = root.join(day.replace('-', "/"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("rollout-{day}.jsonl"));
        let mut f = File::create(&path).unwrap();
        for line in session(day, model, input) {
            writeln!(f, "{line}").unwrap();
        }
        path
    }

    fn ms(day: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(&format!("{day}T00:00:00Z"))
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn missing_root_is_empty() {
        let p =
            std::env::temp_dir().join(format!("collector-codex-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        assert!(CodexUsageSource::new(p).rows_since(0).unwrap().is_empty());
    }

    #[test]
    fn discovers_files_in_nested_date_directories() {
        let tmp = TestRoot::new("nested");
        write_session(tmp.path(), "2026-08-07", "gpt-5", 100);
        write_session(tmp.path(), "2026-08-08", "gpt-5-mini", 50);
        let rows = CodexUsageSource::new(tmp.path().to_path_buf())
            .rows_since(0)
            .unwrap();
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.model.as_str(), r.tokens.input.value()))
            .collect();
        assert_eq!(got, [("gpt-5", 100), ("gpt-5-mini", 50)]);
        assert_eq!(rows[0].source_message_id, "s-2026-08-07:0");
    }

    #[test]
    fn rows_since_excludes_older_rows() {
        let tmp = TestRoot::new("since");
        write_session(tmp.path(), "2026-08-07", "gpt-5", 100);
        write_session(tmp.path(), "2026-08-08", "gpt-5", 50);
        let rows = CodexUsageSource::new(tmp.path().to_path_buf())
            .rows_since(ms("2026-08-08"))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tokens.input.value(), 50);
    }

    #[test]
    fn files_untouched_since_the_watermark_are_not_read() {
        let tmp = TestRoot::new("mtime");
        let path = write_session(tmp.path(), "2026-08-08", "gpt-5", 50);
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms("2026-08-01") as u64);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // The row is newer than the watermark, but the file says it was not
        // touched since: trusting mtime keeps big trees cheap to scan.
        let rows = CodexUsageSource::new(tmp.path().to_path_buf())
            .rows_since(ms("2026-08-05"))
            .unwrap();
        assert!(rows.is_empty());
    }
}
