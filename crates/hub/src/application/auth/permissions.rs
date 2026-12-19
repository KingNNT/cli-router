//! Permission names and the effective permission set of a caller.

use std::collections::BTreeSet;

use globset::{Glob, GlobMatcher};

/// The seeded permission names, in catalogue order.
pub const CATALOGUE: &[&str] = &[
    "llm.invoke:*",
    "usage.ingest",
    "usage.read",
    "usage.read_all",
    "credentials.read",
    "credentials.write",
    "models.read",
    "models.write",
    "settings.write",
    "keys.manage",
    "users.manage",
];

/// Prefix of the model-scoped invoke permissions.
pub const INVOKE_PREFIX: &str = "llm.invoke:";

/// True for a catalogue name or `llm.invoke:` followed by a valid glob.
pub fn is_valid_permission(name: &str) -> bool {
    if CATALOGUE.contains(&name) {
        return true;
    }
    match name.strip_prefix(INVOKE_PREFIX) {
        Some(glob) => !glob.is_empty() && Glob::new(glob).is_ok(),
        None => false,
    }
}

/// The effective permissions of one caller (direct ∪ role permissions).
#[derive(Debug, Clone, Default)]
pub struct PermissionSet {
    names: BTreeSet<String>,
    invoke: Vec<GlobMatcher>,
}

impl PermissionSet {
    pub fn from_names(names: impl IntoIterator<Item = String>) -> Self {
        let names: BTreeSet<String> = names.into_iter().collect();
        let invoke = names
            .iter()
            .filter_map(|n| n.strip_prefix(INVOKE_PREFIX))
            .filter(|g| !g.is_empty())
            .filter_map(|g| Glob::new(g).ok())
            .map(|g| g.compile_matcher())
            .collect();
        Self { names, invoke }
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// True when some `llm.invoke:<glob>` matches the full model string.
    pub fn may_invoke(&self, model: &str) -> bool {
        self.invoke.iter().any(|m| m.is_match(model))
    }

    /// Whether a holder of this set may grant `requested` to a key:
    /// held exactly, or an invoke glob under `llm.invoke:*`.
    pub fn covers(&self, requested: &str) -> bool {
        if self.has(requested) {
            return true;
        }
        requested.starts_with(INVOKE_PREFIX) && self.has("llm.invoke:*")
    }

    /// Sorted permission names.
    pub fn names(&self) -> Vec<String> {
        self.names.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> PermissionSet {
        PermissionSet::from_names(names.iter().map(|s| s.to_string()))
    }

    #[test]
    fn invoke_star_allows_everything() {
        let p = set(&["llm.invoke:*"]);
        assert!(p.may_invoke("claude-opus-4"));
        assert!(p.may_invoke("zai/glm-4.7"));
    }

    #[test]
    fn glob_matches_full_model_string() {
        let p = set(&["llm.invoke:glm-*"]);
        assert!(p.may_invoke("glm-4.7"));
        assert!(!p.may_invoke("zai/glm-4.7"));
        assert!(set(&["llm.invoke:zai/*"]).may_invoke("zai/glm-4.7"));
        assert!(!set(&["usage.read"]).may_invoke("glm-4.7"));
    }

    #[test]
    fn covers_requires_exact_glob_or_star() {
        let owner = set(&["llm.invoke:glm-*", "usage.read"]);
        assert!(owner.covers("llm.invoke:glm-*"));
        assert!(!owner.covers("llm.invoke:glm-4*"));
        assert!(owner.covers("usage.read"));
        assert!(!owner.covers("usage.ingest"));
        let star = set(&["llm.invoke:*"]);
        assert!(star.covers("llm.invoke:glm-*"));
        assert!(star.covers("llm.invoke:glm-4*"));
        assert!(!star.covers("usage.read"));
    }

    #[test]
    fn invalid_permission_names_are_rejected() {
        assert!(!is_valid_permission("llm.invoke:"));
        assert!(!is_valid_permission("llm.invoke:["));
        assert!(!is_valid_permission("foo"));
        assert!(is_valid_permission("llm.invoke:glm-*"));
        assert!(is_valid_permission("users.manage"));
    }

    #[test]
    fn names_are_sorted() {
        assert_eq!(
            set(&["usage.read", "keys.manage"]).names(),
            vec!["keys.manage".to_string(), "usage.read".to_string()]
        );
        assert!(set(&["keys.manage"]).has("keys.manage"));
        assert_eq!(CATALOGUE.len(), 11);
        assert!(CATALOGUE.contains(&"llm.invoke:*"));
        assert_eq!(INVOKE_PREFIX, "llm.invoke:");
    }
}
