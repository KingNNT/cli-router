use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use chrono::DateTime;
use serde::Deserialize;

use crate::adapters::gateways::modified_ms;
use crate::application::dto::{CollectedRow, SourceKind};
use crate::application::ports::{UsageSource, sort_rows};
use shared::adapters::AdapterError;
use shared::application::errors::ApplicationError;
use shared::domain::value_objects::{ModelId, TokenBreakdown, TokenCount};

pub fn default_projects_root() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".claude").join("projects")
}

/// Reads Claude Code session transcripts under `root` (`~/.claude/projects`).
pub struct ClaudeCodeUsageSource {
    root: PathBuf,
}

impl ClaudeCodeUsageSource {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

/// Walks the whole tree rather than only `<project>/*.jsonl`: Claude Code
/// writes sub-agent transcripts one level deeper, at
/// `<project>/<session-id>/subagents/agent-*.jsonl`, and those rows carry the
/// model the sub-agent actually ran on. Files last modified before
/// `since_ms` are skipped: they hold no newer rows.
fn collect_jsonl(
    dir: &Path,
    since_ms: i64,
    out: &mut Vec<CollectedRow>,
) -> Result<(), AdapterError> {
    for entry in std::fs::read_dir(dir).map_err(io_err)? {
        let path = entry.map_err(io_err)?.path();
        if path.is_dir() {
            collect_jsonl(&path, since_ms, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("jsonl")
            && modified_ms(&path) >= since_ms
        {
            parse_jsonl_into(&path, out)?;
        }
    }
    Ok(())
}

fn parse_jsonl_into(path: &Path, out: &mut Vec<CollectedRow>) -> Result<(), AdapterError> {
    let reader = BufReader::new(File::open(path).map_err(io_err)?);
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(evt) = serde_json::from_str::<TranscriptEvent>(&line) else {
            continue; // tolerate malformed lines
        };
        if evt.event_type.as_deref() != Some("assistant") {
            continue;
        }
        let Some(message) = evt.message else { continue };
        let Some(usage) = message.usage else { continue };
        let Some(model) = message.model.and_then(|m| ModelId::new(m).ok()) else {
            continue;
        };
        let Some(ts) = evt.timestamp else { continue };
        let Ok(at) = DateTime::parse_from_rfc3339(&ts) else {
            continue;
        };
        // message.id, else the request (shared by the message's content-block
        // lines), else the line's own uuid.
        let Some(id) = [message.id, evt.request_id, evt.uuid]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
        else {
            continue;
        };
        out.push(CollectedRow {
            source: SourceKind::ClaudeCode,
            source_message_id: id,
            session_id: evt.session_id.unwrap_or_default(),
            project: evt.cwd.unwrap_or_default(),
            model,
            provider: "anthropic".into(),
            occurred_at_ms: at.timestamp_millis(),
            tokens: TokenBreakdown {
                input: TokenCount::new(usage.input_tokens.unwrap_or(0)),
                output: TokenCount::new(usage.output_tokens.unwrap_or(0)),
                reasoning: TokenCount::default(),
                cache_read: TokenCount::new(usage.cache_read_input_tokens.unwrap_or(0)),
                cache_write: TokenCount::new(usage.cache_creation_input_tokens.unwrap_or(0)),
            },
            source_cost_usd: None,
        });
    }
    Ok(())
}

/// Claude Code writes one line per content block of a response, each with
/// the same `message.id` and usage. Keeps the last line of each id, so a
/// message counts once.
fn last_per_message(rows: Vec<CollectedRow>) -> Vec<CollectedRow> {
    let mut slot: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<CollectedRow> = Vec::with_capacity(rows.len());
    for r in rows {
        match slot.get(&r.source_message_id) {
            Some(&i) => out[i] = r,
            None => {
                slot.insert(r.source_message_id.clone(), out.len());
                out.push(r);
            }
        }
    }
    out
}

fn io_err(e: std::io::Error) -> AdapterError {
    AdapterError::DataMapping(format!("claude code io: {}", e))
}

impl UsageSource for ClaudeCodeUsageSource {
    fn kind(&self) -> SourceKind {
        SourceKind::ClaudeCode
    }

    fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError> {
        let mut rows = Vec::new();
        if self.root.exists() {
            collect_jsonl(&self.root, since_ms, &mut rows).map_err(ApplicationError::from)?;
        }
        let mut rows = last_per_message(rows);
        rows.retain(|r| r.occurred_at_ms >= since_ms);
        sort_rows(&mut rows);
        Ok(rows)
    }
}

#[derive(Deserialize)]
struct TranscriptEvent {
    #[serde(rename = "type")]
    event_type: Option<String>,
    timestamp: Option<String>,
    uuid: Option<String>,
    /// Shared by every content-block line of one API response.
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    cwd: Option<String>,
    message: Option<TranscriptMessage>,
}

#[derive(Deserialize)]
struct TranscriptMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<TranscriptUsage>,
}

#[derive(Deserialize)]
struct TranscriptUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "collector-cc-test-{}-{}",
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

    fn write_jsonl(dir: &Path, name: &str, lines: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut f = File::create(dir.join(name)).unwrap();
        for line in lines {
            writeln!(f, "{}", line).unwrap();
        }
    }

    fn rows(root: &Path, since: i64) -> Vec<CollectedRow> {
        ClaudeCodeUsageSource::new(root.to_path_buf())
            .rows_since(since)
            .unwrap()
    }

    #[test]
    fn missing_or_empty_root_is_empty() {
        let tmp = TestRoot::new("empty");
        assert!(rows(tmp.path(), 0).is_empty());
        assert!(rows(&tmp.path().join("nope"), 0).is_empty());
    }

    #[test]
    fn parses_single_assistant_event() {
        let tmp = TestRoot::new("single");
        let line = r#"{"type":"assistant","uuid":"u1","timestamp":"2026-04-23T09:55:36.350Z","sessionId":"s1","cwd":"/my/project","message":{"id":"msg_1","model":"claude-opus-4-7","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":3,"cache_creation_input_tokens":2}}}"#;
        write_jsonl(&tmp.path().join("-my-project"), "a.jsonl", &[line]);
        let got = rows(tmp.path(), 0);
        assert_eq!(got.len(), 1);
        let r = &got[0];
        assert_eq!(r.source_message_id, "msg_1");
        assert_eq!(r.session_id, "s1");
        assert_eq!(r.project, "/my/project");
        assert_eq!(r.model.as_str(), "claude-opus-4-7");
        assert_eq!(r.provider, "anthropic");
        assert_eq!(r.date().to_string(), "2026-04-23");
        assert_eq!(r.tokens.input.value(), 10);
        assert_eq!(r.tokens.output.value(), 5);
        assert_eq!(r.tokens.cache_read.value(), 3);
        assert_eq!(r.tokens.cache_write.value(), 2);
        assert_eq!(r.source_cost_usd, None);
    }

    #[test]
    fn non_assistant_and_malformed_lines_are_skipped() {
        let tmp = TestRoot::new("skip");
        let user = r#"{"type":"user","uuid":"u0","timestamp":"2026-04-23T09:55:36.350Z","sessionId":"s1","cwd":"/p"}"#;
        let asst = r#"{"type":"assistant","uuid":"u1","timestamp":"2026-04-23T10:00:00Z","sessionId":"s1","cwd":"/p","message":{"model":"m","usage":{"input_tokens":100}}}"#;
        write_jsonl(
            &tmp.path().join("-p"),
            "a.jsonl",
            &[user, asst, "{not json}"],
        );
        let got = rows(tmp.path(), 0);
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].source_message_id, "u1",
            "no message.id: falls back to uuid"
        );
    }

    #[test]
    fn claude_code_repeated_message_id_is_one_row() {
        let tmp = TestRoot::new("dup");
        let block = |uuid: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","uuid":"{uuid}","timestamp":"2026-04-23T10:00:00Z","sessionId":"s","cwd":"/p","message":{{"id":"msg_1","model":"opus","usage":{{"input_tokens":100,"output_tokens":{out}}}}}}}"#
            )
        };
        let (a, b) = (block("u1", 5), block("u2", 7));
        write_jsonl(&tmp.path().join("-p"), "a.jsonl", &[&a, &b]);
        let got = rows(tmp.path(), 0);
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].tokens.output.value(),
            7,
            "the last line of the message wins"
        );
    }

    #[test]
    fn a_message_without_an_id_is_keyed_by_its_request() {
        let tmp = TestRoot::new("noid");
        let block = |uuid: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","uuid":"{uuid}","requestId":"req_1","timestamp":"2026-04-23T10:00:00Z","sessionId":"s","cwd":"/p","message":{{"model":"opus","usage":{{"input_tokens":100,"output_tokens":{out}}}}}}}"#
            )
        };
        let (a, b) = (block("u1", 5), block("u2", 7));
        write_jsonl(&tmp.path().join("-p"), "a.jsonl", &[&a, &b]);
        let got = rows(tmp.path(), 0);
        assert_eq!(got.len(), 1, "one message, two content blocks");
        assert_eq!(got[0].source_message_id, "req_1");
    }

    #[test]
    fn parses_subagent_transcripts_in_nested_dirs() {
        let tmp = TestRoot::new("subagents");
        let proj = tmp.path().join("-p");
        write_jsonl(
            &proj,
            "s1.jsonl",
            &[
                r#"{"type":"assistant","uuid":"u1","timestamp":"2026-04-23T09:00:00Z","sessionId":"s1","cwd":"/p","message":{"id":"m1","model":"opus","usage":{"input_tokens":100}}}"#,
            ],
        );
        write_jsonl(
            &proj.join("s1").join("subagents"),
            "agent-a1.jsonl",
            &[
                r#"{"type":"assistant","uuid":"u2","timestamp":"2026-04-23T09:30:00Z","sessionId":"s1","cwd":"/p","message":{"id":"m2","model":"sonnet","usage":{"input_tokens":40}}}"#,
            ],
        );
        let got = rows(tmp.path(), 0);
        let models: Vec<_> = got.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(models, ["opus", "sonnet"]);
    }

    #[test]
    fn rows_since_excludes_older_rows() {
        let tmp = TestRoot::new("range");
        let lines = [
            r#"{"type":"assistant","uuid":"new","timestamp":"2026-04-23T09:00:00Z","sessionId":"s","cwd":"/p","message":{"model":"m","usage":{"input_tokens":100}}}"#,
            r#"{"type":"assistant","uuid":"old","timestamp":"2026-03-01T09:00:00Z","sessionId":"s","cwd":"/p","message":{"model":"m","usage":{"input_tokens":999}}}"#,
        ];
        write_jsonl(&tmp.path().join("-p"), "a.jsonl", &lines);
        let since = chrono::DateTime::parse_from_rfc3339("2026-04-01T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let got = rows(tmp.path(), since);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].source_message_id, "new");
    }
}
