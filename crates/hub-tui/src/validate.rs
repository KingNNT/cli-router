//! Pure validation logic for the credential form modal.
//!
//! No I/O, no ratatui, no async — just functions on `ConfigPayload` /
//! `CredentialPayload` shapes. Easy to unit-test.

use crate::app::ProviderModeInput;
use hub_api::{AuthPayload, ConfigPayload, CredentialPayload};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormError {
    EmptyName,
    InvalidNameChars,
    DuplicateName,
    EmptyAuthValue,
    /// Renaming would orphan these model targets / quota rules.
    RenameBlockedBy(Vec<String>),
    /// The daemon rejects a model target naming a disabled credential.
    DisableBlockedBy(Vec<String>),
}

impl std::fmt::Display for FormError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FormError::EmptyName => write!(f, "name is required"),
            FormError::InvalidNameChars => {
                write!(f, "name may contain only letters, digits, '-' and '_'")
            }
            FormError::DuplicateName => write!(f, "a credential with this name already exists"),
            FormError::EmptyAuthValue => write!(f, "auth value is required for api_key and bearer"),
            FormError::RenameBlockedBy(refs) => {
                write!(f, "cannot rename: referenced by {}", refs.join(", "))
            }
            FormError::DisableBlockedBy(models) => write!(
                f,
                "cannot disable: named by {} — remove those targets in the web UI, or pick monitor",
                models.join(", ")
            ),
        }
    }
}

/// Inputs needed to validate. The caller owns a richer modal struct, but
/// validation only needs these.
pub struct FormInputs<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub anthropic_base_url: Option<&'a str>,
    pub openai_base_url: Option<&'a str>,
    pub thinking_mode: Option<&'a str>,
    /// Which endpoint(s) the proxy may use: `both`, `anthropic`, `openai`.
    pub format_mode: Option<&'a str>,
    pub sanitize_empty_tools: bool,
    /// How far the credential participates: serving, watched-only, or off.
    pub mode: ProviderModeInput,
    /// Preserved per-credential concurrency cap (not yet editable in the form).
    pub max_concurrent: Option<usize>,
    pub auth: &'a AuthPayload,
    /// `None` for Add, `Some(original_index)` for Edit.
    pub editing_index: Option<usize>,
    /// `None` for Add, `Some(original_name)` for Edit.
    pub original_name: Option<&'a str>,
}

/// Validate the form against the current config and return a freshly built
/// `CredentialPayload` if everything checks out. Caller is responsible for
/// inserting/replacing it in the cached config.
pub fn validate_provider_form(
    input: &FormInputs<'_>,
    cfg: &ConfigPayload,
) -> Result<CredentialPayload, FormError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(FormError::EmptyName);
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(FormError::InvalidNameChars);
    }

    // Duplicate name check.
    let dup = cfg
        .credentials
        .iter()
        .enumerate()
        .any(|(i, p)| p.name == name && Some(i) != input.editing_index);
    if dup {
        return Err(FormError::DuplicateName);
    }

    // Auth value presence.
    match input.auth {
        AuthPayload::ApiKey { value } | AuthPayload::Bearer { value }
            if value.trim().is_empty() =>
        {
            return Err(FormError::EmptyAuthValue);
        }
        _ => {}
    }

    // Rename blocked by model targets or quota rules naming the old name.
    if let (Some(orig), Some(_)) = (input.original_name, input.editing_index)
        && orig != name
    {
        let refs = credential_references(orig, cfg);
        if !refs.is_empty() {
            return Err(FormError::RenameBlockedBy(refs));
        }
    }

    if input.mode == ProviderModeInput::Disabled {
        let models = models_naming(input.original_name.unwrap_or(name), cfg);
        if !models.is_empty() {
            return Err(FormError::DisableBlockedBy(models));
        }
    }

    Ok(CredentialPayload {
        name: name.to_string(),
        kind: input.kind.to_string(),
        mode: Some(input.mode.label().to_string()),
        enabled: input.mode == ProviderModeInput::Enabled,
        auth: input.auth.clone(),
        anthropic_base_url: input
            .anthropic_base_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        openai_base_url: input
            .openai_base_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        thinking_mode: if input.kind == "minimax" {
            input.thinking_mode.map(str::to_string)
        } else {
            None
        },
        format_mode: input.format_mode.map(str::to_string),
        max_concurrent: input.max_concurrent,
        sanitize_empty_tools: if input.kind == "kimi" {
            Some(input.sanitize_empty_tools)
        } else {
            None
        },
    })
}

/// `model '<name>'` for every model entry with a target naming `credential`.
fn models_naming(credential: &str, cfg: &ConfigPayload) -> Vec<String> {
    cfg.models
        .iter()
        .filter(|m| m.targets.iter().any(|t| t.credential == credential))
        .map(|m| format!("model '{}'", m.name))
        .collect()
}

/// Everything that names `credential`: model entries, then quota rules
/// (`quota rule <index>`). Mirrors the daemon's delete/rename 409 check.
pub fn credential_references(credential: &str, cfg: &ConfigPayload) -> Vec<String> {
    let mut refs = models_naming(credential, cfg);
    refs.extend(
        cfg.quota
            .iter()
            .enumerate()
            .filter(|(_, q)| q.provider == credential)
            .map(|(i, _)| format!("quota rule {i}")),
    );
    refs
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_api::{
        AffinityPayload, ModelEntryPayload, ModelTargetPayload, QuotaPayload,
        RouterSettingsPayload, RoutingStrategyPayload,
    };

    fn empty_cfg() -> ConfigPayload {
        ConfigPayload {
            port: 8787,
            credentials: vec![],
            models: vec![],
            quota: vec![],
            affinity: AffinityPayload {
                enabled: true,
                headers: vec![],
            },
            router: RouterSettingsPayload::default(),
        }
    }

    fn credential(name: &str) -> CredentialPayload {
        CredentialPayload {
            name: name.into(),
            kind: "anthropic".into(),
            mode: None,
            enabled: true,
            auth: AuthPayload::ApiKey { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            sanitize_empty_tools: None,
        }
    }

    fn model(name: &str, credentials: &[&str]) -> ModelEntryPayload {
        ModelEntryPayload {
            name: name.into(),
            strategy: RoutingStrategyPayload::default(),
            targets: credentials
                .iter()
                .map(|c| ModelTargetPayload {
                    credential: c.to_string(),
                    model: "*".into(),
                    thinking_level: None,
                    thinking_force: false,
                    format: None,
                })
                .collect(),
        }
    }

    fn quota(credential: &str) -> QuotaPayload {
        QuotaPayload {
            provider: credential.into(),
            window: "1d".into(),
            max_requests: Some(10),
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 80,
        }
    }

    fn inputs<'a>(name: &'a str, auth: &'a AuthPayload) -> FormInputs<'a> {
        FormInputs {
            name,
            kind: "anthropic",
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            auth,
            editing_index: None,
            original_name: None,
            sanitize_empty_tools: false,
            mode: ProviderModeInput::Enabled,
        }
    }

    #[test]
    fn a_parked_provider_is_sent_as_monitor_and_not_enabled() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("parked", &auth);
        input.mode = ProviderModeInput::Monitor;

        let payload = validate_provider_form(&input, &cfg).unwrap();

        assert_eq!(payload.mode.as_deref(), Some("monitor"));
        assert!(
            !payload.enabled,
            "the legacy flag must not advertise a parked provider as serving"
        );
    }

    #[test]
    fn an_active_provider_is_sent_as_enabled() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let payload = validate_provider_form(&inputs("live", &auth), &cfg).unwrap();
        assert_eq!(payload.mode.as_deref(), Some("enabled"));
        assert!(payload.enabled);
    }

    #[test]
    fn empty_name_rejected() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let r = validate_provider_form(&inputs("", &auth), &cfg);
        assert_eq!(r, Err(FormError::EmptyName));
    }

    #[test]
    fn whitespace_only_name_rejected() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let r = validate_provider_form(&inputs("   ", &auth), &cfg);
        assert_eq!(r, Err(FormError::EmptyName));
    }

    #[test]
    fn invalid_name_chars_rejected() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        for bad in &["a/b", "a b", "a.b", "a!b"] {
            let r = validate_provider_form(&inputs(bad, &auth), &cfg);
            assert_eq!(r, Err(FormError::InvalidNameChars), "input: {bad}");
        }
    }

    #[test]
    fn duplicate_name_on_add_rejected() {
        let mut cfg = empty_cfg();
        cfg.credentials.push(credential("foo"));
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let r = validate_provider_form(&inputs("foo", &auth), &cfg);
        assert_eq!(r, Err(FormError::DuplicateName));
    }

    #[test]
    fn duplicate_name_on_edit_at_different_index_rejected() {
        let mut cfg = empty_cfg();
        cfg.credentials.push(credential("foo"));
        cfg.credentials.push(credential("bar"));
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("foo", &auth);
        input.editing_index = Some(1); // editing "bar", trying to rename to "foo"
        input.original_name = Some("bar");
        let r = validate_provider_form(&input, &cfg);
        assert_eq!(r, Err(FormError::DuplicateName));
    }

    #[test]
    fn edit_keeping_same_name_allowed() {
        let mut cfg = empty_cfg();
        cfg.credentials.push(credential("foo"));
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("foo", &auth);
        input.editing_index = Some(0);
        input.original_name = Some("foo");
        let p = validate_provider_form(&input, &cfg).unwrap();
        assert_eq!(p.name, "foo");
    }

    #[test]
    fn empty_api_key_value_rejected() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey {
            value: "   ".into(),
        };
        let r = validate_provider_form(&inputs("foo", &auth), &cfg);
        assert_eq!(r, Err(FormError::EmptyAuthValue));
    }

    #[test]
    fn empty_bearer_value_rejected() {
        let cfg = empty_cfg();
        let auth = AuthPayload::Bearer { value: "".into() };
        let r = validate_provider_form(&inputs("foo", &auth), &cfg);
        assert_eq!(r, Err(FormError::EmptyAuthValue));
    }

    #[test]
    fn oauth_with_no_tokens_ok() {
        let cfg = empty_cfg();
        let auth = AuthPayload::AnthropicOAuth {
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at_ms: 0,
        };
        let p = validate_provider_form(&inputs("foo", &auth), &cfg).unwrap();
        assert!(matches!(p.auth, AuthPayload::AnthropicOAuth { .. }));
    }

    #[test]
    fn kimi_provider_preserves_sanitize_empty_tools() {
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let cfg = empty_cfg();
        let input = FormInputs {
            name: "kimi-main",
            kind: "kimi",
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            auth: &auth,
            editing_index: None,
            original_name: None,
            sanitize_empty_tools: true,
            mode: ProviderModeInput::Enabled,
        };

        let provider = validate_provider_form(&input, &cfg).unwrap();
        assert_eq!(provider.sanitize_empty_tools, Some(true));
    }

    #[test]
    fn non_kimi_provider_drops_sanitize_empty_tools() {
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let cfg = empty_cfg();
        let input = FormInputs {
            name: "zai-main",
            kind: "zai",
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            auth: &auth,
            editing_index: None,
            original_name: None,
            sanitize_empty_tools: true,
            mode: ProviderModeInput::Enabled,
        };

        let provider = validate_provider_form(&input, &cfg).unwrap();
        assert_eq!(provider.sanitize_empty_tools, None);
    }

    #[test]
    fn rename_blocked_by_model_target_and_quota_rule() {
        let mut cfg = empty_cfg();
        cfg.credentials.push(credential("foo"));
        cfg.models.push(model("*", &["foo"]));
        cfg.quota.push(quota("foo"));
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("bar", &auth);
        input.editing_index = Some(0);
        input.original_name = Some("foo");
        let r = validate_provider_form(&input, &cfg);
        assert_eq!(
            r,
            Err(FormError::RenameBlockedBy(vec![
                "model '*'".into(),
                "quota rule 0".into()
            ]))
        );
    }

    #[test]
    fn disabling_a_credential_named_by_a_model_is_blocked() {
        let mut cfg = empty_cfg();
        cfg.credentials.push(credential("foo"));
        cfg.models.push(model("smart", &["other", "foo"]));
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("foo", &auth);
        input.editing_index = Some(0);
        input.original_name = Some("foo");
        input.mode = ProviderModeInput::Disabled;
        assert_eq!(
            validate_provider_form(&input, &cfg),
            Err(FormError::DisableBlockedBy(vec!["model 'smart'".into()]))
        );

        // Parking (monitor) stays legal: the router just skips the target.
        input.mode = ProviderModeInput::Monitor;
        assert!(validate_provider_form(&input, &cfg).is_ok());
    }

    #[test]
    fn credential_references_lists_models_then_quota_rules() {
        let mut cfg = empty_cfg();
        cfg.models.push(model("opus-*", &["a", "b"]));
        cfg.models.push(model("*", &["b", "c"]));
        cfg.quota.push(quota("x"));
        cfg.quota.push(quota("a"));
        assert_eq!(
            credential_references("a", &cfg),
            vec!["model 'opus-*'".to_string(), "quota rule 1".to_string()]
        );
        assert!(credential_references("z", &cfg).is_empty());
    }

    #[test]
    fn base_urls_normalized_and_optional() {
        let cfg = empty_cfg();
        let auth = AuthPayload::ApiKey { value: "k".into() };
        let mut input = inputs("foo", &auth);
        input.anthropic_base_url = Some("  https://api.example  ");
        input.openai_base_url = Some("");
        let p = validate_provider_form(&input, &cfg).unwrap();
        assert_eq!(p.anthropic_base_url.as_deref(), Some("https://api.example"));
        assert_eq!(p.openai_base_url, None);
    }
}
