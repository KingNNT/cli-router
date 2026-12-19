//! String/column mappings for config rows, shared by the storage adapters
//! and the SQLite importer.

use crate::config::{
    AuthConfig, ConfigError, FormatMode, ProviderKind, RoutingStrategy, ThinkingMode,
};

pub fn parse_kind(s: &str) -> ProviderKind {
    match s.trim().to_ascii_lowercase().as_str() {
        "anthropic" => ProviderKind::Anthropic,
        "zai" | "z.ai" | "z-ai" => ProviderKind::Zai,
        "deepseek" | "deep_seek" => ProviderKind::DeepSeek,
        "openai" | "open_ai" => ProviderKind::OpenAi,
        "codex" => ProviderKind::Codex,
        "minimax" => ProviderKind::Minimax,
        "kimi" | "moonshot" => ProviderKind::Kimi,
        "opencode_go" | "opencode-go" => ProviderKind::OpencodeGo,
        "muse" => ProviderKind::Muse,
        _ => ProviderKind::Anthropic,
    }
}

pub fn kind_to_str(k: ProviderKind) -> &'static str {
    match k {
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Zai => "zai",
        ProviderKind::DeepSeek => "deepseek",
        ProviderKind::OpenAi => "openai",
        ProviderKind::Codex => "codex",
        ProviderKind::Minimax => "minimax",
        ProviderKind::Kimi => "kimi",
        ProviderKind::OpencodeGo => "opencode_go",
        ProviderKind::Muse => "muse",
    }
}

pub fn parse_strategy(s: &str) -> RoutingStrategy {
    match s {
        "round_robin" => RoutingStrategy::RoundRobin,
        _ => RoutingStrategy::Failover,
    }
}

pub fn strategy_to_str(s: RoutingStrategy) -> &'static str {
    match s {
        RoutingStrategy::Failover => "failover",
        RoutingStrategy::RoundRobin => "round_robin",
    }
}

/// Rebuild a credential's auth from its stored columns. `name` only labels
/// the error: an `auth_type` this build does not know (including the removed
/// `passthrough` and `codex_auto`) fails the load rather than guessing.
pub fn columns_to_auth(
    name: &str,
    auth_type: &str,
    api_key: Option<String>,
    bearer: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_at_ms: Option<u64>,
) -> Result<AuthConfig, ConfigError> {
    Ok(match auth_type {
        "api_key" => AuthConfig::ApiKey {
            value: api_key.unwrap_or_default(),
        },
        "bearer" => AuthConfig::Bearer {
            value: bearer.unwrap_or_default(),
        },
        "anthropic_oauth" => AuthConfig::AnthropicOAuth {
            access_token: access_token.unwrap_or_default(),
            refresh_token: refresh_token.unwrap_or_default(),
            expires_at_ms: expires_at_ms.unwrap_or(0),
        },
        "openai_oauth" => AuthConfig::OpenAiOAuth {
            access_token: access_token.unwrap_or_default(),
            refresh_token: refresh_token.unwrap_or_default(),
            expires_at_ms: expires_at_ms.unwrap_or(0),
        },
        t => {
            return Err(ConfigError::Validation(format!(
                "credential '{name}': unknown auth type '{t}'"
            )));
        }
    })
}

#[allow(clippy::type_complexity)]
pub fn auth_to_columns(
    auth: &AuthConfig,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u64>,
) {
    match auth {
        AuthConfig::ApiKey { value } => (
            "api_key".into(),
            Some(value.clone()),
            None,
            None,
            None,
            None,
        ),
        AuthConfig::Bearer { value } => {
            ("bearer".into(), None, Some(value.clone()), None, None, None)
        }
        AuthConfig::AnthropicOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => (
            "anthropic_oauth".into(),
            None,
            None,
            Some(access_token.clone()),
            Some(refresh_token.clone()),
            Some(*expires_at_ms),
        ),
        AuthConfig::OpenAiOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => (
            "openai_oauth".into(),
            None,
            None,
            Some(access_token.clone()),
            Some(refresh_token.clone()),
            Some(*expires_at_ms),
        ),
    }
}

pub fn format_mode_to_str(m: FormatMode) -> &'static str {
    match m {
        FormatMode::Both => "both",
        FormatMode::Anthropic => "anthropic",
        FormatMode::OpenAi => "openai",
    }
}

pub fn parse_format_mode(s: &str) -> FormatMode {
    match s {
        "anthropic" => FormatMode::Anthropic,
        "openai" => FormatMode::OpenAi,
        _ => FormatMode::Both,
    }
}

pub fn thinking_mode_to_str(m: ThinkingMode) -> &'static str {
    match m {
        ThinkingMode::SplitOnly => "split_only",
        ThinkingMode::StripAll => "strip_all",
    }
}

pub fn parse_thinking_mode(s: &str) -> ThinkingMode {
    match s {
        "strip_all" => ThinkingMode::StripAll,
        _ => ThinkingMode::SplitOnly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_auth_type_is_an_error() {
        for t in ["passthrough", "codex_auto", "bogus"] {
            let err = columns_to_auth("acct", t, None, None, None, None, None).unwrap_err();
            assert_eq!(
                err.to_string(),
                ConfigError::Validation(format!("credential 'acct': unknown auth type '{t}'"))
                    .to_string()
            );
        }
    }

    #[test]
    fn known_auth_types_round_trip() {
        let auth = AuthConfig::ApiKey { value: "k".into() };
        let (t, key, bearer, at, rt, exp) = auth_to_columns(&auth);
        let back = columns_to_auth("acct", &t, key, bearer, at, rt, exp).unwrap();
        assert!(matches!(back, AuthConfig::ApiKey { value } if value == "k"));
    }
}
