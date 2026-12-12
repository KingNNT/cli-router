//! `GET /admin/provider-kinds`: per-kind metadata built from the proxy's own
//! tables, so admin clients don't keep a copy of the per-kind rules.

use super::admin::kind_to_str;
use crate::adapters::providers::{thinking, upstream};
use crate::config::ProviderKind;
use proxy_admin_api::{ProviderKindInfo, ProviderKindsResponse};

#[derive(Default)]
pub struct GetProviderKinds;

impl GetProviderKinds {
    pub fn new() -> Self {
        Self
    }

    pub fn execute(&self) -> ProviderKindsResponse {
        ProviderKindsResponse {
            kinds: ProviderKind::ALL.into_iter().map(info).collect(),
        }
    }
}

fn info(kind: ProviderKind) -> ProviderKindInfo {
    let (anthropic, openai) = upstream::default_urls(kind);
    ProviderKindInfo {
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
        preset_model_formats: upstream::preset_model_formats(kind).map(str::to_string),
        suggested_test_model: kind.suggested_test_model().map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Vec<proxy_admin_api::ProviderKindInfo> {
        GetProviderKinds::new().execute().kinds
    }

    #[test]
    fn provider_kinds_covers_every_kind() {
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
    fn provider_kinds_sources_proxy_tables() {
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
            assert_eq!(
                info.preset_model_formats.as_deref(),
                upstream::preset_model_formats(kind)
            );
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
