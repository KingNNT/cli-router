//! ListModels — the model names a client can request (`GET /v1/models`).

use crate::config::Config;
use std::sync::{Arc, RwLock};

/// One advertised model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEntry {
    pub id: String,
    /// Alias → `"cli-router"`; literal routing rule → its primary provider.
    pub owned_by: String,
}

pub struct ListModels {
    config: Arc<RwLock<Config>>,
}

impl ListModels {
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self { config }
    }

    /// Aliases in config order, then routing rules whose pattern is a literal
    /// model name (no glob metacharacters), without duplicates.
    pub fn execute(&self) -> Vec<ModelEntry> {
        let cfg = self.config.read().expect("config rwlock poisoned");
        let mut seen = std::collections::HashSet::new();
        let aliases = cfg.models.iter().map(|m| ModelEntry {
            id: m.name.clone(),
            owned_by: "cli-router".into(),
        });
        let literals = cfg.routing.iter().filter_map(|r| {
            let pattern = r.match_spec.model.as_deref()?;
            let literal = !pattern.is_empty() && !pattern.contains(['*', '?', '[', '{']);
            literal.then(|| ModelEntry {
                id: pattern.to_string(),
                owned_by: r.provider.clone(),
            })
        });
        aliases
            .chain(literals)
            .filter(|e| seen.insert(e.id.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{MatchSpec, ModelAlias, ModelTarget, RoutingRule, RoutingStrategy};

    fn rule(pattern: Option<&str>, provider: &str) -> RoutingRule {
        RoutingRule {
            match_spec: MatchSpec {
                model: pattern.map(str::to_string),
            },
            provider: provider.into(),
            fallback: vec![],
            strategy: RoutingStrategy::Failover,
            priority: None,
        }
    }

    fn alias(name: &str) -> ModelAlias {
        ModelAlias {
            name: name.into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![ModelTarget {
                provider: "zai".into(),
                model: "glm-5".into(),
            }],
        }
    }

    fn list(routing: Vec<RoutingRule>, models: Vec<ModelAlias>) -> Vec<ModelEntry> {
        let cfg = Config {
            port: 0,
            proxy_db: Default::default(),
            pricing_db: Default::default(),
            providers: vec![],
            routing,
            affinity: Default::default(),
            quota: vec![],
            models,
            router: Default::default(),
        };
        ListModels::new(Arc::new(RwLock::new(cfg))).execute()
    }

    fn entry(id: &str, owned_by: &str) -> ModelEntry {
        ModelEntry {
            id: id.into(),
            owned_by: owned_by.into(),
        }
    }

    #[test]
    fn aliases_come_first_then_literal_rules() {
        let out = list(
            vec![
                rule(Some("deepseek-chat"), "deepseek"),
                rule(Some("glm-5"), "zai"),
            ],
            vec![alias("smart"), alias("fast")],
        );
        assert_eq!(
            out,
            vec![
                entry("smart", "cli-router"),
                entry("fast", "cli-router"),
                entry("deepseek-chat", "deepseek"),
                entry("glm-5", "zai"),
            ]
        );
    }

    #[test]
    fn glob_rules_are_not_listed() {
        let out = list(
            vec![
                rule(None, "a"),
                rule(Some("*"), "a"),
                rule(Some("claude-*"), "a"),
                rule(Some("gpt-?"), "a"),
                rule(Some("[ab]x"), "a"),
                rule(Some("{a,b}"), "a"),
            ],
            vec![],
        );
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn duplicates_keep_the_first_entry() {
        let out = list(
            vec![
                rule(Some("smart"), "zai"),
                rule(Some("glm-5"), "zai"),
                rule(Some("glm-5"), "b"),
            ],
            vec![alias("smart")],
        );
        assert_eq!(
            out,
            vec![entry("smart", "cli-router"), entry("glm-5", "zai")]
        );
    }
}
