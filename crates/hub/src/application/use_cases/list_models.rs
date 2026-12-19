//! ListModels — the model names a client can request (`GET /v1/models`).

use crate::application::auth::Principal;
use crate::config::Config;
use std::sync::{Arc, RwLock};

/// One advertised model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEntry {
    pub id: String,
    /// Always `"cli-router"`: a model entry may span several credentials.
    pub owned_by: String,
}

pub struct ListModels {
    config: Arc<RwLock<Config>>,
}

impl ListModels {
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self { config }
    }

    /// Every model entry name the caller may invoke, in list order — exact
    /// names and wildcard patterns alike, so a client sees the globs it can
    /// match.
    pub fn execute(&self, caller: &Principal) -> Vec<ModelEntry> {
        let cfg = self.config.read().expect("config rwlock poisoned");
        cfg.models
            .iter()
            .filter(|m| caller.permissions.may_invoke(&m.name))
            .map(|m| ModelEntry {
                id: m.name.clone(),
                owned_by: "cli-router".into(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelTarget, RoutingStrategy, ThinkingLevel};

    fn model(name: &str) -> crate::config::ModelEntry {
        crate::config::ModelEntry {
            name: name.into(),
            strategy: RoutingStrategy::Failover,
            targets: vec![ModelTarget {
                credential: "zai".into(),
                model: "glm-5".into(),
                thinking_level: ThinkingLevel::Unset,
                thinking_force: false,
                format: None,
            }],
        }
    }

    fn caller(names: &[&str]) -> Principal {
        Principal {
            user_id: 1,
            username: "t".into(),
            api_key_id: None,
            permissions: crate::application::auth::PermissionSet::from_names(
                names.iter().map(|s| s.to_string()),
            ),
        }
    }

    fn list(models: Vec<crate::config::ModelEntry>) -> Vec<ModelEntry> {
        let cfg = Config {
            port: 0,
            credentials: vec![],
            affinity: Default::default(),
            quota: vec![],
            models,
            router: Default::default(),
        };
        ListModels::new(Arc::new(RwLock::new(cfg))).execute(&caller(&["llm.invoke:*"]))
    }

    #[test]
    fn lists_every_model_entry_name_in_order_including_wildcards() {
        let ids: Vec<String> = list(vec![model("smart"), model("minimax-*"), model("*")])
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["smart", "minimax-*", "*"]);
    }

    #[test]
    fn every_entry_is_owned_by_the_router() {
        assert!(
            list(vec![model("a"), model("b")])
                .iter()
                .all(|e| e.owned_by == "cli-router")
        );
    }

    #[test]
    fn lists_only_models_the_caller_may_invoke() {
        let cfg = Config {
            port: 0,
            credentials: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![model("glm-5"), model("smart"), model("glm-*")],
            router: Default::default(),
        };
        let ids: Vec<String> = ListModels::new(Arc::new(RwLock::new(cfg)))
            .execute(&caller(&["llm.invoke:glm-*", "usage.read"]))
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["glm-5", "glm-*"]);
    }
}
