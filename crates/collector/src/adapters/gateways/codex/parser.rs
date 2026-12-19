//! Parser for Codex CLI rollout files (`~/.codex/sessions/**/rollout-*.jsonl`).
//!
//! Codex emits one `token_count` event per API request. The event carries no
//! model or turn id, so the model is taken from the most recent `turn_context`
//! line — parsing must be sequential and stateful.
//!
//! Codex Desktop-format rollouts (`originator: "Codex Desktop"`) omit
//! `turn_context` entirely, so their `token_count` events never get a model
//! and are skipped by the `current_model` check below. On the sample examined,
//! every skipped Desktop event carried zero tokens in each of
//! `input_tokens`/`output_tokens`/`cached_input_tokens`/
//! `cache_write_input_tokens` — only the aggregate `total_tokens` was
//! non-zero — so nothing is lost today. A future Desktop format that
//! populates those buckets would under-report silently; there is no model
//! field anywhere in the Desktop `session_meta` to fall back to.

use chrono::DateTime;
use serde::Deserialize;

use crate::application::dto::{CollectedRow, SourceKind};
use shared::domain::value_objects::{ModelId, TokenBreakdown, TokenCount};

/// One line of a rollout file. Every line has a `type`; the shape of `payload`
/// depends on it, so all payload fields are optional and shared across variants.
#[derive(Deserialize)]
struct RolloutLine {
    #[serde(rename = "type")]
    line_type: Option<String>,
    timestamp: Option<String>,
    payload: Option<Payload>,
}

#[derive(Deserialize)]
struct Payload {
    /// Present on `event_msg` lines: `"token_count"`, `"agent_message"`, …
    #[serde(rename = "type")]
    payload_type: Option<String>,
    /// `session_meta` only. Present in a minority of real files; when both
    /// this and `id` are present they hold the same value and `session_id`
    /// wins.
    session_id: Option<String>,
    /// `session_meta` only. Present in the large majority of real files
    /// where `session_id` is absent — the fallback source of the session id.
    id: Option<String>,
    /// `session_meta` and `turn_context`.
    cwd: Option<String>,
    /// `turn_context` only.
    model: Option<String>,
    /// `event_msg` / `token_count` only.
    info: Option<TokenInfo>,
}

#[derive(Deserialize)]
struct TokenInfo {
    total_token_usage: Option<TokenUsage>,
    last_token_usage: Option<TokenUsage>,
}

/// `PartialEq` drives duplicate detection: Codex re-emits a `token_count`
/// event without a matching request, and the re-emission repeats the previous
/// event's `total_token_usage` field for field.
#[derive(Deserialize, Clone, PartialEq)]
// Fields are compared as a unit for duplicate detection.
#[allow(dead_code)]
struct TokenUsage {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

/// Codex reports `input_tokens` inclusive of both cache buckets, and
/// `reasoning_output_tokens` inside `output_tokens`. The domain's buckets are
/// disjoint — `TokenBreakdown::total()` sums all five — so the cache counts are
/// subtracted out and reasoning is left at zero.
fn to_breakdown(u: &TokenUsage) -> TokenBreakdown {
    let cached = u.cached_input_tokens.unwrap_or(0);
    let written = u.cache_write_input_tokens.unwrap_or(0);
    let fresh = u
        .input_tokens
        .unwrap_or(0)
        .saturating_sub(cached)
        .saturating_sub(written);
    TokenBreakdown {
        input: TokenCount::new(fresh),
        output: TokenCount::new(u.output_tokens.unwrap_or(0)),
        reasoning: TokenCount::default(),
        cache_read: TokenCount::new(cached),
        cache_write: TokenCount::new(written),
    }
}

/// Parse one rollout file's lines, appending a row per API request.
///
/// A row's id is `{session_id}:{n}`, `n` counting the rows this file emits.
/// Emission is deterministic, so ids stay put as the file grows.
/// `fallback_session` (the file stem) stands in when no `session_meta` came
/// first.
///
/// Tolerant by design: a malformed line, an unparseable timestamp, or an
/// invalid model/project is skipped on its own so one bad line cannot hide the
/// rest of the session.
pub fn parse_rollout(
    lines: impl Iterator<Item = String>,
    fallback_session: &str,
    out: &mut Vec<CollectedRow>,
) {
    let mut emitted: usize = 0;
    let mut session_id = String::new();
    let mut session_cwd: Option<String> = None;
    let mut current_model: Option<String> = None;
    let mut current_cwd: Option<String> = None;
    let mut prev_total: Option<TokenUsage> = None;

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(evt) = serde_json::from_str::<RolloutLine>(&line) else {
            continue; // tolerate malformed lines
        };
        let Some(payload) = evt.payload else { continue };

        match evt.line_type.as_deref() {
            Some("session_meta") => {
                if let Some(id) = payload.session_id.or(payload.id) {
                    session_id = id;
                }
                if payload.cwd.is_some() {
                    session_cwd = payload.cwd;
                }
            }
            Some("turn_context") => {
                if payload.model.is_some() {
                    current_model = payload.model;
                }
                if payload.cwd.is_some() {
                    current_cwd = payload.cwd;
                }
            }
            Some("event_msg") => {
                if payload.payload_type.as_deref() != Some("token_count") {
                    continue;
                }
                let Some(info) = payload.info else { continue };

                // Re-emitted events repeat the running total verbatim.
                if let Some(total) = info.total_token_usage {
                    if prev_total.as_ref() == Some(&total) {
                        continue;
                    }
                    prev_total = Some(total);
                }

                let Some(last) = info.last_token_usage else {
                    continue;
                };
                let Some(model_str) = current_model.as_deref() else {
                    continue; // no turn_context seen yet — model unknown
                };
                let cwd = current_cwd
                    .as_deref()
                    .or(session_cwd.as_deref())
                    .unwrap_or_default();
                let Some(ts) = evt.timestamp.as_deref() else {
                    continue;
                };
                let Ok(dt) = DateTime::parse_from_rfc3339(ts) else {
                    continue;
                };
                let Ok(model) = ModelId::new(model_str) else {
                    continue;
                };
                let session = if session_id.is_empty() {
                    fallback_session
                } else {
                    session_id.as_str()
                };
                out.push(CollectedRow {
                    source: SourceKind::Codex,
                    source_message_id: format!("{session}:{emitted}"),
                    session_id: session.to_string(),
                    project: cwd.to_string(),
                    model,
                    provider: "openai".into(),
                    occurred_at_ms: dt.timestamp_millis(),
                    tokens: to_breakdown(&last),
                    source_cost_usd: None,
                });
                emitted += 1;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = r#"{"timestamp":"2026-08-08T12:20:57.961Z","type":"session_meta","payload":{"session_id":"s1","cwd":"/proj","cli_version":"0.147.0"}}"#;
    const CTX: &str = r#"{"timestamp":"2026-08-08T12:20:58.074Z","type":"turn_context","payload":{"turn_id":"t1","cwd":"/proj","model":"gpt-5.6-sol"}}"#;
    const COUNT: &str = r#"{"timestamp":"2026-08-08T12:21:05.540Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":32542,"cached_input_tokens":32435,"cache_write_input_tokens":104,"output_tokens":174,"reasoning_output_tokens":18,"total_tokens":32716},"last_token_usage":{"input_tokens":32542,"cached_input_tokens":32435,"cache_write_input_tokens":104,"output_tokens":174,"reasoning_output_tokens":18,"total_tokens":32716},"model_context_window":258400}}}"#;

    fn parse(lines: &[&str]) -> Vec<CollectedRow> {
        let mut out = Vec::new();
        parse_rollout(lines.iter().map(|s| s.to_string()), "file-stem", &mut out);
        out
    }

    const SECOND: &str = r#"{"timestamp":"2026-08-08T12:22:05.540Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":40000,"cached_input_tokens":32435,"cache_write_input_tokens":104,"output_tokens":200,"total_tokens":40200},"last_token_usage":{"input_tokens":100,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":26,"total_tokens":126}}}}"#;

    #[test]
    fn ids_are_the_session_and_ordinal() {
        let rows = parse(&[META, CTX, COUNT, COUNT, SECOND]);
        let ids: Vec<_> = rows.iter().map(|r| r.source_message_id.as_str()).collect();
        assert_eq!(ids, ["s1:0", "s1:1"]);
        assert_eq!(rows[0].provider, "openai");
        assert_eq!(rows[0].source, SourceKind::Codex);
        assert_eq!(rows[0].source_cost_usd, None);
    }

    #[test]
    fn codex_ids_are_stable_when_the_file_grows() {
        let before = parse(&[META, CTX, COUNT]);
        let after = parse(&[META, CTX, COUNT, SECOND]);
        assert_eq!(before[0].source_message_id, after[0].source_message_id);
        assert_eq!(after.len(), 2);
    }

    #[test]
    fn a_file_without_session_meta_uses_the_file_stem() {
        let rows = parse(&[CTX, COUNT]);
        assert_eq!(rows[0].source_message_id, "file-stem:0");
    }

    #[test]
    fn parses_one_request_into_one_record() {
        let records = parse(&[META, CTX, COUNT]);
        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.model.as_str(), "gpt-5.6-sol");
        assert_eq!(r.project.as_str(), "/proj");
        assert_eq!(r.session_id, "s1");
        assert_eq!(r.date().to_string(), "2026-08-08");
    }

    #[test]
    fn input_tokens_exclude_cached_and_written() {
        // Codex reports input_tokens inclusive of both cache buckets:
        // 32542 = 3 fresh + 32435 cached + 104 written.
        let records = parse(&[META, CTX, COUNT]);
        let t = records[0].tokens;
        assert_eq!(t.input.value(), 3);
        assert_eq!(t.cache_read.value(), 32435);
        assert_eq!(t.cache_write.value(), 104);
    }

    #[test]
    fn reasoning_stays_zero_because_it_is_inside_output() {
        let records = parse(&[META, CTX, COUNT]);
        let t = records[0].tokens;
        assert_eq!(t.output.value(), 174);
        assert_eq!(t.reasoning.value(), 0);
        // total() must not double-count: 3 + 174 + 0 + 32435 + 104
        assert_eq!(t.total().value(), 32716);
    }

    #[test]
    fn input_underflow_saturates_to_zero() {
        let odd = r#"{"timestamp":"2026-08-08T12:21:05.540Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":40,"cache_write_input_tokens":0,"output_tokens":1,"total_tokens":11},"last_token_usage":{"input_tokens":10,"cached_input_tokens":40,"cache_write_input_tokens":0,"output_tokens":1,"total_tokens":11}}}}"#;
        let records = parse(&[META, CTX, odd]);
        assert_eq!(records[0].tokens.input.value(), 0);
        assert_eq!(records[0].tokens.cache_read.value(), 40);
    }

    #[test]
    fn repeated_total_usage_is_counted_once() {
        // Same event emitted twice — identical total_token_usage.
        let records = parse(&[META, CTX, COUNT, COUNT]);
        assert_eq!(records.len(), 1);
    }

    #[test]
    fn distinct_totals_are_both_counted() {
        let second = r#"{"timestamp":"2026-08-08T12:22:05.540Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":40000,"cached_input_tokens":32435,"cache_write_input_tokens":104,"output_tokens":200,"total_tokens":40200},"last_token_usage":{"input_tokens":100,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":26,"total_tokens":126}}}}"#;
        let records = parse(&[META, CTX, COUNT, second]);
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].tokens.input.value(), 100);
        assert_eq!(records[1].tokens.output.value(), 26);
    }

    #[test]
    fn model_comes_from_the_most_recent_turn_context() {
        let ctx2 = r#"{"timestamp":"2026-08-08T12:30:00.000Z","type":"turn_context","payload":{"turn_id":"t2","cwd":"/proj","model":"gpt-5.6-terra"}}"#;
        let count2 = r#"{"timestamp":"2026-08-08T12:30:05.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":99999,"total_tokens":99999},"last_token_usage":{"input_tokens":500,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":50,"total_tokens":550}}}}"#;
        let records = parse(&[META, CTX, COUNT, ctx2, count2]);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].model.as_str(), "gpt-5.6-sol");
        assert_eq!(records[1].model.as_str(), "gpt-5.6-terra");
        assert_eq!(records[1].tokens.input.value(), 500);
    }

    #[test]
    fn token_count_before_any_turn_context_is_skipped() {
        let records = parse(&[META, COUNT]);
        assert!(records.is_empty());
    }

    #[test]
    fn malformed_and_irrelevant_lines_are_tolerated() {
        let junk = "{not json}";
        let other_event = r#"{"timestamp":"2026-08-08T12:21:00.000Z","type":"event_msg","payload":{"type":"agent_message","message":"hi"}}"#;
        let response_item = r#"{"timestamp":"2026-08-08T12:21:01.000Z","type":"response_item","payload":{"type":"message"}}"#;
        let records = parse(&[META, junk, CTX, other_event, response_item, COUNT, ""]);
        assert_eq!(records.len(), 1);
    }

    #[test]
    fn project_falls_back_to_session_meta_cwd() {
        let ctx_no_cwd = r#"{"timestamp":"2026-08-08T12:20:58.074Z","type":"turn_context","payload":{"turn_id":"t1","model":"gpt-5.6-sol"}}"#;
        let records = parse(&[META, ctx_no_cwd, COUNT]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].project.as_str(), "/proj");
    }

    #[test]
    fn session_id_falls_back_to_payload_id_when_session_id_is_absent() {
        // Most real rollout files carry `id`, not `session_id`, on session_meta.
        let meta_id_only = r#"{"timestamp":"2026-08-08T12:20:57.961Z","type":"session_meta","payload":{"id":"s-from-id","cwd":"/proj","cli_version":"0.147.0"}}"#;
        let records = parse(&[meta_id_only, CTX, COUNT]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session_id, "s-from-id");
    }

    #[test]
    fn session_id_wins_when_both_session_id_and_id_are_present() {
        let meta_both = r#"{"timestamp":"2026-08-08T12:20:57.961Z","type":"session_meta","payload":{"session_id":"s-session-id","id":"s-id","cwd":"/proj","cli_version":"0.147.0"}}"#;
        let records = parse(&[meta_both, CTX, COUNT]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session_id, "s-session-id");
    }
}
