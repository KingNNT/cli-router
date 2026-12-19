//! One-way migration from the legacy `providers` + `routing_rules` +
//! `model_aliases` tables to the `credentials` + `models` tables.
//!
//! The legacy rows are read through private structs defined here, not through
//! the public config types, so removing those types later does not touch this
//! file.

use std::collections::HashSet;

use globset::Glob;
use rusqlite::Connection;

use super::config_columns::{columns_to_auth, parse_kind};
use super::db_config::save_model_list;
use crate::config::{
    AuthConfig, ConfigError, CredentialConfig, FormatMode, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, RoutingStrategy, ThinkingLevel, ThinkingMode, WireFormat, is_wildcard_model_name,
};

/// A `providers` row.
struct LegacyProvider {
    name: String,
    kind: ProviderKind,
    mode: ProviderMode,
    auth: AuthConfig,
    anthropic_base_url: Option<String>,
    openai_base_url: Option<String>,
    format_mode: FormatMode,
    thinking_mode: ThinkingMode,
    thinking_level: ThinkingLevel,
    thinking_force: bool,
    max_concurrent: Option<usize>,
    sanitize_empty_tools: bool,
    /// `glob=format` pairs joined by commas, as stored.
    model_formats: Option<String>,
}

/// A `routing_rules` row.
struct LegacyRule {
    priority: i64,
    /// The `model_glob` column; `*` is the catch-all.
    glob: String,
    provider: String,
    fallback: Vec<String>,
    strategy: RoutingStrategy,
}

/// A `model_aliases` row, targets as `(provider, upstream model)`.
struct LegacyAlias {
    name: String,
    strategy: RoutingStrategy,
    targets: Vec<(String, String)>,
}

/// Replace the contents of `credentials` and `models` with the legacy tables
/// converted. Safe to re-run: it clears the new tables first, so it always
/// reflects the legacy tables as they are now, all in one transaction. A
/// database without a `providers` table (already migrated away) is left alone.
pub fn migrate_legacy_model_list(conn: &Connection) -> Result<(), ConfigError> {
    let tx = conn.unchecked_transaction().map_err(db_err)?;
    copy_legacy_model_list(&tx)?;
    tx.commit().map_err(db_err)
}

/// [`migrate_legacy_model_list`] without its own transaction, for a caller
/// that must make further changes (dropping the legacy tables) atomically
/// with the copy.
pub(crate) fn copy_legacy_model_list(conn: &Connection) -> Result<(), ConfigError> {
    if !table_exists(conn, "providers")? {
        return Ok(());
    }
    let providers = read_providers(conn)?;
    let rules = read_rules(conn)?;
    let aliases = read_aliases(conn)?;
    let (credentials, models) = migrate_legacy(&providers, &rules, &aliases);
    save_model_list(conn, &credentials, &models)
}

fn db_err(e: rusqlite::Error) -> ConfigError {
    ConfigError::Validation(e.to_string())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, ConfigError> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(db_err)
}

fn read_providers(conn: &Connection) -> Result<Vec<LegacyProvider>, ConfigError> {
    let mut stmt = conn
        .prepare(
            "SELECT name, kind, anthropic_base_url, openai_base_url, thinking_mode, auth_type,
                    auth_api_key, auth_bearer, auth_access_token, auth_refresh_token, auth_expires_at_ms,
                    max_concurrent, sanitize_empty_tools, format_mode, thinking_level, thinking_force,
                    model_formats, mode
             FROM providers ORDER BY id",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            let non_empty = |v: Option<String>| v.filter(|s| !s.is_empty());
            Ok(LegacyProvider {
                name: row.get(0)?,
                kind: parse_kind(&row.get::<_, String>(1)?),
                anthropic_base_url: non_empty(row.get(2)?),
                openai_base_url: non_empty(row.get(3)?),
                thinking_mode: match row.get::<_, String>(4)?.as_str() {
                    "strip_all" => ThinkingMode::StripAll,
                    _ => ThinkingMode::SplitOnly,
                },
                auth: columns_to_auth(
                    &row.get::<_, String>(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                ),
                max_concurrent: row.get::<_, Option<i64>>(11)?.map(|v| v.max(0) as usize),
                sanitize_empty_tools: row.get::<_, i64>(12)? != 0,
                format_mode: match row.get::<_, String>(13)?.as_str() {
                    "anthropic" => FormatMode::Anthropic,
                    "openai" => FormatMode::OpenAi,
                    _ => FormatMode::Both,
                },
                thinking_level: ThinkingLevel::parse(&row.get::<_, String>(14)?)
                    .unwrap_or_default(),
                thinking_force: row.get::<_, i64>(15)? != 0,
                model_formats: non_empty(row.get(16)?),
                mode: ProviderMode::parse(&row.get::<_, String>(17)?).unwrap_or_default(),
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

fn read_rules(conn: &Connection) -> Result<Vec<LegacyRule>, ConfigError> {
    let mut stmt = conn
        .prepare(
            "SELECT priority, model_glob, provider, fallback, strategy
             FROM routing_rules ORDER BY priority, id",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            let fallback: String = row.get(3)?;
            Ok(LegacyRule {
                priority: row.get(0)?,
                glob: row.get(1)?,
                provider: row.get(2)?,
                fallback: fallback
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
                strategy: parse_strategy(&row.get::<_, String>(4)?),
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

fn read_aliases(conn: &Connection) -> Result<Vec<LegacyAlias>, ConfigError> {
    #[derive(serde::Deserialize)]
    struct StoredTarget {
        provider: String,
        model: String,
    }
    if !table_exists(conn, "model_aliases")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT name, strategy, targets FROM model_aliases ORDER BY position")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(db_err)?;
    rows.map(|r| {
        let (name, strategy, targets) = r.map_err(db_err)?;
        let targets: Vec<StoredTarget> = serde_json::from_str(&targets).map_err(|e| {
            ConfigError::Validation(format!("alias '{name}': invalid stored targets: {e}"))
        })?;
        Ok(LegacyAlias {
            name,
            strategy: parse_strategy(&strategy),
            targets: targets.into_iter().map(|t| (t.provider, t.model)).collect(),
        })
    })
    .collect()
}

fn parse_strategy(s: &str) -> RoutingStrategy {
    match s {
        "round_robin" => RoutingStrategy::RoundRobin,
        _ => RoutingStrategy::Failover,
    }
}

/// Parse a provider's `glob=format[,glob=format]*` string. Entries that no
/// longer parse are skipped: the admin API rejected them when they were saved.
fn parse_legacy_model_formats(s: &str) -> Vec<(String, WireFormat)> {
    s.split(',')
        .filter_map(|segment| {
            let (glob, format) = segment.trim().split_once('=')?;
            let glob = glob.trim();
            let format = match format.trim().to_ascii_lowercase().as_str() {
                "anthropic" => WireFormat::Anthropic,
                "openai" => WireFormat::OpenAi,
                "responses" => WireFormat::Responses,
                _ => return None,
            };
            (!glob.is_empty()).then(|| (glob.to_string(), format))
        })
        .collect()
}

/// The wire format a provider's `model_formats` forced for `model`, first
/// matching glob wins.
fn legacy_format_for(formats: &[(String, WireFormat)], model: &str) -> Option<WireFormat> {
    formats
        .iter()
        .find(|(glob, _)| {
            Glob::new(glob)
                .map(|g| g.compile_matcher().is_match(model))
                .unwrap_or(false)
        })
        .map(|(_, format)| *format)
}

/// The glob of the first rule in `earlier` that matches `name`, when `name`
/// is a literal (non-glob) name. A literal becomes an exact model entry, and
/// exact names are checked before any wildcard, so such a rule changes from
/// shadowed to reachable.
fn earlier_glob_shadowing<'a>(earlier: &[&'a LegacyRule], name: &str) -> Option<&'a str> {
    if is_wildcard_model_name(name) {
        return None;
    }
    earlier
        .iter()
        .filter(|r| is_wildcard_model_name(&r.glob))
        .find(|r| {
            Glob::new(&r.glob)
                .map(|g| g.compile_matcher().is_match(name))
                .unwrap_or(false)
        })
        .map(|r| r.glob.as_str())
}

/// Convert legacy rows to the credential and model lists.
///
/// Model order: aliases first (exact names, so position only matters between
/// wildcards), then routing rules by `priority` then input position. A
/// provider's `model_formats` globs become models placed immediately before the
/// first rule that names the provider as primary, so they still win over it,
/// but only when that rule's glob is `*`: ahead of a narrower rule they would
/// capture models the old router sent elsewhere. Otherwise, and for a provider
/// with formats but no rule, they are appended after all rules. Disabled
/// providers get none. A later model whose name is already taken is dropped
/// with a warning, matching the old first-match-wins behaviour.
fn migrate_legacy(
    providers: &[LegacyProvider],
    rules: &[LegacyRule],
    aliases: &[LegacyAlias],
) -> (Vec<CredentialConfig>, Vec<ModelEntry>) {
    let credentials = providers
        .iter()
        .map(|p| CredentialConfig {
            name: p.name.clone(),
            mode: p.mode,
            kind: p.kind,
            auth: p.auth.clone(),
            anthropic_base_url: p.anthropic_base_url.clone(),
            openai_base_url: p.openai_base_url.clone(),
            format_mode: p.format_mode,
            thinking_mode: p.thinking_mode,
            max_concurrent: p.max_concurrent,
            sanitize_empty_tools: p.sanitize_empty_tools,
        })
        .collect();

    let provider = |name: &str| providers.iter().find(|p| p.name == name);
    let target = |credential: &str, model: &str, format: Option<WireFormat>| {
        let source = provider(credential);
        ModelTarget {
            credential: credential.to_string(),
            model: model.to_string(),
            thinking_level: source.map(|p| p.thinking_level).unwrap_or_default(),
            thinking_force: source.is_some_and(|p| p.thinking_force),
            format,
        }
    };

    let mut models: Vec<ModelEntry> = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut push = |models: &mut Vec<ModelEntry>, entry: ModelEntry| {
        if taken.contains(&entry.name) {
            let providers: Vec<&str> = entry
                .targets
                .iter()
                .map(|t| t.credential.as_str())
                .collect();
            tracing::warn!(
                model = %entry.name,
                providers = ?providers,
                "legacy migration dropped a later entry whose model name is already taken"
            );
            return;
        }
        taken.insert(entry.name.clone());
        models.push(entry);
    };

    for alias in aliases {
        let targets = alias
            .targets
            .iter()
            .map(|(credential, model)| {
                let format = provider(credential)
                    .and_then(|p| p.model_formats.as_deref())
                    .and_then(|s| legacy_format_for(&parse_legacy_model_formats(s), model));
                target(credential, model, format)
            })
            .collect();
        push(
            &mut models,
            ModelEntry {
                name: alias.name.clone(),
                strategy: alias.strategy,
                targets,
            },
        );
    }

    let format_models = |provider: &LegacyProvider| -> Vec<ModelEntry> {
        // A disabled provider cannot be a model target (validation rejects it).
        if provider.mode == ProviderMode::Disabled {
            return Vec::new();
        }
        let Some(formats) = provider.model_formats.as_deref() else {
            return Vec::new();
        };
        parse_legacy_model_formats(formats)
            .into_iter()
            .map(|(glob, format)| ModelEntry {
                name: glob,
                strategy: RoutingStrategy::Failover,
                targets: vec![target(&provider.name, "*", Some(format))],
            })
            .collect()
    };

    let mut ordered_rules: Vec<&LegacyRule> = rules.iter().collect();
    ordered_rules.sort_by_key(|r| r.priority);
    let mut formats_emitted: HashSet<&str> = HashSet::new();
    let mut seen_primary: HashSet<&str> = HashSet::new();
    for (i, rule) in ordered_rules.iter().enumerate() {
        if let Some(earlier) = earlier_glob_shadowing(&ordered_rules[..i], &rule.glob) {
            tracing::warn!(
                model = %rule.glob,
                credential = %rule.provider,
                earlier_glob = %earlier,
                "legacy rule is a literal name that an earlier glob rule also matched; it was \
                 shadowed before and now routes to its own credential"
            );
        }
        // Only the catch-all can be preceded by format models without
        // changing which model reaches which provider.
        if let Some(p) = provider(&rule.provider)
            && seen_primary.insert(p.name.as_str())
            && rule.glob == "*"
            && formats_emitted.insert(p.name.as_str())
        {
            for entry in format_models(p) {
                push(&mut models, entry);
            }
        }
        let targets = std::iter::once(&rule.provider)
            .chain(&rule.fallback)
            .map(|credential| target(credential, "*", None))
            .collect();
        push(
            &mut models,
            ModelEntry {
                name: rule.glob.clone(),
                strategy: rule.strategy,
                targets,
            },
        );
    }
    for p in providers {
        if formats_emitted.insert(p.name.as_str()) {
            for entry in format_models(p) {
                push(&mut models, entry);
            }
        }
    }

    (credentials, models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::validate_model_list;

    fn provider(name: &str, kind: ProviderKind) -> LegacyProvider {
        LegacyProvider {
            name: name.into(),
            kind,
            mode: ProviderMode::Enabled,
            auth: AuthConfig::Passthrough,
            anthropic_base_url: None,
            openai_base_url: None,
            format_mode: FormatMode::Both,
            thinking_mode: ThinkingMode::SplitOnly,
            thinking_level: ThinkingLevel::Unset,
            thinking_force: false,
            max_concurrent: None,
            sanitize_empty_tools: false,
            model_formats: None,
        }
    }

    fn rule(priority: i64, glob: &str, provider: &str, fallback: &[&str]) -> LegacyRule {
        LegacyRule {
            priority,
            glob: glob.into(),
            provider: provider.into(),
            fallback: fallback.iter().map(|s| s.to_string()).collect(),
            strategy: RoutingStrategy::Failover,
        }
    }

    fn passthrough(credential: &str) -> ModelTarget {
        ModelTarget {
            credential: credential.into(),
            model: "*".into(),
            thinking_level: ThinkingLevel::Unset,
            thinking_force: false,
            format: None,
        }
    }

    fn names(models: &[ModelEntry]) -> Vec<&str> {
        models.iter().map(|m| m.name.as_str()).collect()
    }

    #[test]
    fn a_rule_becomes_a_passthrough_model_named_by_its_glob() {
        let (credentials, models) = migrate_legacy(
            &[provider("deepseek", ProviderKind::DeepSeek)],
            &[rule(0, "deepseek", "deepseek", &[])],
            &[],
        );
        assert_eq!(credentials.len(), 1);
        assert_eq!(
            models,
            vec![ModelEntry {
                name: "deepseek".into(),
                strategy: RoutingStrategy::Failover,
                targets: vec![passthrough("deepseek")],
            }]
        );
    }

    #[test]
    fn a_literal_rule_after_a_matching_glob_is_detected_and_order_is_unchanged() {
        let providers = [
            provider("minimax", ProviderKind::Minimax),
            provider("deepseek", ProviderKind::DeepSeek),
        ];
        let rules = [
            rule(0, "*", "minimax", &[]),
            rule(1, "deepseek", "deepseek", &[]),
        ];
        let ordered: Vec<&LegacyRule> = rules.iter().collect();
        assert_eq!(earlier_glob_shadowing(&ordered[..1], "deepseek"), Some("*"));
        assert_eq!(earlier_glob_shadowing(&ordered[..1], "glm-*"), None);
        assert_eq!(earlier_glob_shadowing(&ordered[..0], "deepseek"), None);
        let (_, models) = migrate_legacy(&providers, &rules, &[]);
        assert_eq!(names(&models), ["*", "deepseek"]);
    }

    #[test]
    fn a_rule_keeps_fallback_order_and_strategy() {
        let mut r = rule(0, "glm-*", "a", &["c", "b"]);
        r.strategy = RoutingStrategy::RoundRobin;
        let providers = [
            provider("a", ProviderKind::Zai),
            provider("b", ProviderKind::Zai),
            provider("c", ProviderKind::Zai),
        ];
        let (_, models) = migrate_legacy(&providers, &[r], &[]);
        assert_eq!(models[0].strategy, RoutingStrategy::RoundRobin);
        assert_eq!(
            models[0].targets,
            vec![passthrough("a"), passthrough("c"), passthrough("b")]
        );
    }

    #[test]
    fn an_alias_keeps_its_targets() {
        let alias = LegacyAlias {
            name: "smart".into(),
            strategy: RoutingStrategy::RoundRobin,
            targets: vec![
                ("zai".into(), "glm-5".into()),
                ("deepseek".into(), "deepseek-chat".into()),
            ],
        };
        let providers = [
            provider("zai", ProviderKind::Zai),
            provider("deepseek", ProviderKind::DeepSeek),
        ];
        let (_, models) = migrate_legacy(&providers, &[], &[alias]);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "smart");
        assert_eq!(models[0].strategy, RoutingStrategy::RoundRobin);
        let got: Vec<(&str, &str)> = models[0]
            .targets
            .iter()
            .map(|t| (t.credential.as_str(), t.model.as_str()))
            .collect();
        assert_eq!(got, vec![("zai", "glm-5"), ("deepseek", "deepseek-chat")]);
    }

    #[test]
    fn provider_thinking_lands_on_every_generated_target() {
        let mut zai = provider("zai", ProviderKind::Zai);
        zai.thinking_level = ThinkingLevel::High;
        zai.thinking_force = true;
        zai.model_formats = Some("glm-5=openai".into());
        let alias = LegacyAlias {
            name: "smart".into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![("zai".into(), "glm-5".into())],
        };
        let (credentials, models) = migrate_legacy(
            &[zai, provider("plain", ProviderKind::Zai)],
            &[rule(0, "glm-*", "zai", &["plain"])],
            &[alias],
        );
        // thinking is a target property now, so the credential no longer has it
        assert_eq!(credentials[0].name, "zai");
        let from_rule = models.iter().find(|m| m.name == "glm-*").unwrap();
        assert_eq!(from_rule.targets[0].thinking_level, ThinkingLevel::High);
        assert!(from_rule.targets[0].thinking_force);
        assert_eq!(
            from_rule.targets[1].thinking_level,
            ThinkingLevel::Unset,
            "each target takes its own provider's thinking"
        );
        for name in ["smart", "glm-5"] {
            let m = models.iter().find(|m| m.name == name).unwrap();
            assert_eq!(m.targets[0].thinking_level, ThinkingLevel::High, "{name}");
            assert!(m.targets[0].thinking_force, "{name}");
        }
    }

    #[test]
    fn model_formats_become_models_before_the_providers_plain_rule() {
        let mut og = provider("opencode_go", ProviderKind::OpencodeGo);
        og.model_formats = Some("minimax-*=anthropic,grok-4.5=responses".into());
        let (_, models) = migrate_legacy(&[og], &[rule(0, "*", "opencode_go", &[])], &[]);
        assert_eq!(names(&models), vec!["minimax-*", "grok-4.5", "*"]);
        let t = |i: usize| (&models[i].targets[0].model, models[i].targets[0].format);
        assert_eq!(t(0), (&"*".to_string(), Some(WireFormat::Anthropic)));
        assert_eq!(t(1), (&"*".to_string(), Some(WireFormat::Responses)));
        assert_eq!(t(2), (&"*".to_string(), None));
        assert_eq!(models[0].targets[0].credential, "opencode_go");
    }

    #[test]
    fn model_formats_are_appended_when_the_providers_first_rule_is_not_the_catch_all() {
        let mut og = provider("og", ProviderKind::OpencodeGo);
        og.model_formats = Some("minimax-*=anthropic".into());
        let (credentials, models) = migrate_legacy(
            &[og, provider("anthropic", ProviderKind::Anthropic)],
            &[rule(0, "glm-*", "og", &[]), rule(1, "*", "anthropic", &[])],
            &[],
        );
        // minimax-m2 must still reach `anthropic` through `*`; so the og
        // format model cannot sit in front of it.
        assert_eq!(names(&models), vec!["glm-*", "*", "minimax-*"]);
        validate_model_list(&credentials, &models).unwrap();
    }

    #[test]
    fn disabled_providers_get_no_format_models() {
        let mut og = provider("og", ProviderKind::OpencodeGo);
        og.mode = ProviderMode::Disabled;
        og.model_formats = Some("minimax-*=anthropic".into());
        let mut parked = provider("parked", ProviderKind::OpencodeGo);
        parked.mode = ProviderMode::Monitor;
        parked.model_formats = Some("grok-*=responses".into());
        let (credentials, models) = migrate_legacy(
            &[og, parked, provider("p", ProviderKind::Zai)],
            &[rule(0, "*", "p", &[])],
            &[],
        );
        assert_eq!(
            names(&models),
            vec!["*", "grok-*"],
            "monitor keeps its formats"
        );
        validate_model_list(&credentials, &models).unwrap();
    }

    #[test]
    fn migrated_prod_shape_passes_validation() {
        let mut og = provider("opencode_go", ProviderKind::OpencodeGo);
        og.model_formats = Some("minimax-*=anthropic,grok-4.5=responses".into());
        let mut parked = provider("anthropic-b", ProviderKind::Anthropic);
        parked.mode = ProviderMode::Disabled;
        let (credentials, models) = migrate_legacy(
            &[provider("deepseek", ProviderKind::DeepSeek), parked, og],
            &[rule(0, "deepseek", "deepseek", &[])],
            &[],
        );
        validate_model_list(&credentials, &models).unwrap();
    }

    #[test]
    fn model_formats_of_a_provider_without_a_rule_are_appended() {
        let mut og = provider("opencode_go", ProviderKind::OpencodeGo);
        og.model_formats = Some("minimax-*=anthropic".into());
        let (_, models) = migrate_legacy(
            &[provider("deepseek", ProviderKind::DeepSeek), og],
            &[rule(0, "deepseek", "deepseek", &[])],
            &[],
        );
        assert_eq!(names(&models), vec!["deepseek", "minimax-*"]);
    }

    #[test]
    fn alias_targets_pick_up_the_providers_matching_format() {
        let mut og = provider("opencode_go", ProviderKind::OpencodeGo);
        og.model_formats = Some("minimax-*=anthropic".into());
        let alias = LegacyAlias {
            name: "mm".into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![
                ("opencode_go".into(), "minimax-m3".into()),
                ("opencode_go".into(), "kimi-k2".into()),
            ],
        };
        let (_, models) = migrate_legacy(&[og], &[], &[alias]);
        let mm = models.iter().find(|m| m.name == "mm").unwrap();
        assert_eq!(mm.targets[0].format, Some(WireFormat::Anthropic));
        assert_eq!(mm.targets[1].format, None);
    }

    #[test]
    fn rules_are_ordered_by_priority_then_position() {
        let providers = [provider("p", ProviderKind::Zai)];
        let rules = [
            rule(2, "c", "p", &[]),
            rule(0, "a", "p", &[]),
            rule(1, "b1", "p", &[]),
            rule(1, "b2", "p", &[]),
        ];
        let (_, models) = migrate_legacy(&providers, &rules, &[]);
        assert_eq!(names(&models), vec!["a", "b1", "b2", "c"]);
    }

    #[test]
    fn a_later_model_with_a_taken_name_is_dropped() {
        let providers = [
            provider("p", ProviderKind::Zai),
            provider("q", ProviderKind::Zai),
        ];
        let alias = LegacyAlias {
            name: "glm-5".into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![("q".into(), "x".into())],
        };
        let rules = [
            rule(0, "glm-5", "p", &[]),
            rule(1, "*", "p", &[]),
            rule(2, "*", "q", &[]),
        ];
        let (_, models) = migrate_legacy(&providers, &rules, &[alias]);
        assert_eq!(names(&models), vec!["glm-5", "*"]);
        assert_eq!(
            models[0].targets[0].credential, "q",
            "alias wins exact name"
        );
        assert_eq!(models[1].targets[0].credential, "p", "first rule wins");
    }

    #[test]
    fn credentials_keep_everything_that_is_not_per_model() {
        let mut mm = provider("mm", ProviderKind::Minimax);
        mm.mode = ProviderMode::Monitor;
        mm.auth = AuthConfig::Bearer { value: "k".into() };
        mm.anthropic_base_url = Some("https://a".into());
        mm.openai_base_url = Some("https://o".into());
        mm.format_mode = FormatMode::Anthropic;
        mm.thinking_mode = ThinkingMode::StripAll;
        mm.max_concurrent = Some(4);
        mm.sanitize_empty_tools = true;
        let (credentials, _) = migrate_legacy(&[mm], &[], &[]);
        let c = &credentials[0];
        assert_eq!(c.mode, ProviderMode::Monitor);
        assert_eq!(c.kind, ProviderKind::Minimax);
        assert!(matches!(&c.auth, AuthConfig::Bearer { value } if value == "k"));
        assert_eq!(c.anthropic_base_url.as_deref(), Some("https://a"));
        assert_eq!(c.openai_base_url.as_deref(), Some("https://o"));
        assert_eq!(c.format_mode, FormatMode::Anthropic);
        assert_eq!(c.thinking_mode, ThinkingMode::StripAll);
        assert_eq!(c.max_concurrent, Some(4));
        assert!(c.sanitize_empty_tools);
    }
}
