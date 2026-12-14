//! `GET /admin/credential-kinds`: per-kind metadata built from the proxy's own
//! tables, so admin clients don't keep a copy of the per-kind rules.

use super::admin::{kind_to_str, wire_format_to_str};
use crate::adapters::providers::{thinking, upstream};
use crate::config::ProviderKind;
use proxy_admin_api::{CredentialKindInfo, CredentialKindsResponse, SuggestedModel};

#[derive(Default)]
pub struct GetCredentialKinds;

impl GetCredentialKinds {
    pub fn new() -> Self {
        Self
    }

    pub fn execute(&self) -> CredentialKindsResponse {
        CredentialKindsResponse {
            kinds: ProviderKind::ALL.into_iter().map(info).collect(),
        }
    }
}

fn info(kind: ProviderKind) -> CredentialKindInfo {
    let (anthropic, openai) = upstream::default_urls(kind);
    CredentialKindInfo {
        kind: kind_to_str(kind).to_string(),
        label: kind.label().to_string(),
        default_anthropic_base_url: anthropic.map(str::to_string),
        default_openai_base_url: openai.map(str::to_string),
        auth_types: kind.auth_types().iter().map(|t| t.to_string()).collect(),
        thinking_levels: thinking::thinking_levels(kind)
            .iter()
            .map(|l| l.as_str().to_string())
            .collect(),
        supports_thinking_mode: kind.supports_thinking_mode(),
        supports_format_mode: kind.supports_format_mode(),
        supports_sanitize_empty_tools: kind.supports_sanitize_empty_tools(),
        suggested_models: suggested_models(kind),
        suggested_test_model: kind.suggested_test_model().map(str::to_string),
        login_flow: kind.login_flow().map(str::to_string),
    }
}

fn suggested_models(kind: ProviderKind) -> Vec<SuggestedModel> {
    upstream::suggested_models(kind)
        .iter()
        .map(|(name, format)| SuggestedModel {
            name: (*name).to_string(),
            format: wire_format_to_str(*format).to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Vec<proxy_admin_api::CredentialKindInfo> {
        GetCredentialKinds::new().execute().kinds
    }

    #[test]
    fn credential_kinds_covers_every_kind() {
        let names: Vec<String> = kinds().into_iter().map(|k| k.kind).collect();
        assert_eq!(
            names,
            [
                "anthropic",
                "zai",
                "deepseek",
                "openai",
                "codex",
                "minimax",
                "kimi",
                "opencode_go",
                "muse"
            ]
        );
    }

    #[test]
    fn credential_kinds_sources_proxy_tables() {
        let infos = kinds();
        assert_eq!(infos.len(), ProviderKind::ALL.len());
        for (kind, info) in ProviderKind::ALL.into_iter().zip(infos) {
            let (anthropic, openai) = upstream::default_urls(kind);
            assert_eq!(info.default_anthropic_base_url.as_deref(), anthropic);
            assert_eq!(info.default_openai_base_url.as_deref(), openai);
            let levels: Vec<&str> = thinking::thinking_levels(kind)
                .iter()
                .map(|l| l.as_str())
                .collect();
            assert_eq!(info.thinking_levels, levels, "{}", info.kind);
            assert_eq!(info.suggested_models, suggested_models(kind));
        }
    }

    #[test]
    fn thinking_level_strings_parse_back() {
        for info in kinds() {
            for level in &info.thinking_levels {
                assert!(
                    crate::config::ThinkingLevel::parse(level).is_some(),
                    "{}: {level}",
                    info.kind
                );
            }
        }
    }

    #[test]
    fn only_kimi_supports_sanitize_empty_tools() {
        let supported: Vec<String> = kinds()
            .into_iter()
            .filter(|k| k.supports_sanitize_empty_tools)
            .map(|k| k.kind)
            .collect();
        assert_eq!(supported, ["kimi"]);
    }

    #[test]
    fn only_minimax_supports_thinking_mode() {
        let supported: Vec<String> = kinds()
            .into_iter()
            .filter(|k| k.supports_thinking_mode)
            .map(|k| k.kind)
            .collect();
        assert_eq!(supported, ["minimax"]);
    }

    #[test]
    fn format_mode_is_hidden_only_for_codex() {
        let unsupported: Vec<String> = kinds()
            .into_iter()
            .filter(|k| !k.supports_format_mode)
            .map(|k| k.kind)
            .collect();
        assert_eq!(unsupported, ["codex"]);
    }

    fn by_kind<T>(f: impl Fn(&proxy_admin_api::CredentialKindInfo) -> T) -> Vec<(String, T)> {
        kinds().iter().map(|k| (k.kind.clone(), f(k))).collect()
    }

    #[test]
    fn auth_types_per_kind_match_provider_config_spec() {
        const BASIC: &[&str] = &["passthrough", "api_key", "bearer"];
        const OPENAI: &[&str] = &[
            "passthrough",
            "api_key",
            "bearer",
            "openai_oauth",
            "codex_auto",
        ];
        let expected: Vec<(String, Vec<String>)> = [
            (
                "anthropic",
                &["passthrough", "api_key", "bearer", "anthropic_oauth"][..],
            ),
            ("zai", BASIC),
            ("deepseek", BASIC),
            ("openai", OPENAI),
            ("codex", OPENAI),
            ("minimax", BASIC),
            ("kimi", BASIC),
            ("opencode_go", BASIC),
            ("muse", BASIC),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.iter().map(|s| s.to_string()).collect()))
        .collect();
        assert_eq!(by_kind(|k| k.auth_types.clone()), expected);
    }

    #[test]
    fn login_flow_per_kind() {
        let expected: Vec<(String, Option<String>)> = [
            ("anthropic", Some("anthropic_oauth")),
            ("zai", None),
            ("deepseek", None),
            ("openai", Some("openai_oauth")),
            ("codex", Some("openai_oauth")),
            ("minimax", None),
            ("kimi", None),
            ("opencode_go", None),
            ("muse", Some("muse_device")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
        .collect();
        assert_eq!(by_kind(|k| k.login_flow.clone()), expected);
    }

    #[test]
    fn codex_auth_types_include_codex_auto() {
        let codex = kinds().into_iter().find(|k| k.kind == "codex").unwrap();
        assert!(codex.auth_types.iter().any(|t| t == "codex_auto"));
    }

    #[test]
    fn auth_types_are_valid_auth_payload_tags() {
        for info in kinds() {
            assert!(info.auth_types.iter().any(|t| t == "passthrough"));
            for t in &info.auth_types {
                let parsed: Result<proxy_admin_api::AuthPayload, _> =
                    serde_json::from_value(serde_json::json!({
                        "type": t,
                        "value": "x",
                        "access_token": "a",
                        "refresh_token": "r",
                        "expires_at_ms": 0,
                    }));
                assert!(parsed.is_ok(), "{}: {t}", info.kind);
            }
        }
    }

    #[test]
    fn suggested_test_models_match_the_tui_table() {
        let models: Vec<(String, Option<String>)> = kinds()
            .into_iter()
            .map(|k| (k.kind, k.suggested_test_model))
            .collect();
        let expect = |k: &str| -> Option<String> {
            models.iter().find(|(kind, _)| kind == k).unwrap().1.clone()
        };
        assert_eq!(
            expect("anthropic").as_deref(),
            Some("claude-3-5-haiku-latest")
        );
        assert_eq!(expect("zai").as_deref(), Some("glm-4.5-air"));
        assert_eq!(expect("deepseek").as_deref(), Some("deepseek-chat"));
        assert_eq!(expect("openai").as_deref(), Some("gpt-4o-mini"));
        assert_eq!(expect("kimi").as_deref(), Some("kimi-k2-0711-preview"));
        for k in ["codex", "minimax", "opencode_go", "muse"] {
            assert_eq!(expect(k), None, "{k}");
        }
    }
}
