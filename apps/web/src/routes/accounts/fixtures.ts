import type { components } from "@/api/schema";

type Schemas = components["schemas"];

export const ANTHROPIC_STORED_VALUE = "sk-ant-fixture-aaa";
export const ZAI_STORED_VALUE = "zai-fixture-bbb";

export const kinds: Schemas["CredentialKindsResponse"] = {
  kinds: [
    {
      kind: "anthropic",
      label: "Anthropic",
      default_anthropic_base_url: "https://api.anthropic.com",
      default_openai_base_url: null,
      auth_types: ["passthrough", "api_key", "bearer", "anthropic_oauth"],
      thinking_levels: ["off", "low", "medium", "high", "xhigh", "max"],
      supports_thinking_mode: false,
      supports_format_mode: true,
      supports_sanitize_empty_tools: false,
      suggested_models: [],
      suggested_test_model: "claude-3-5-haiku-latest",
      login_flow: "anthropic_oauth",
    },
    {
      kind: "zai",
      label: "Z.ai",
      default_anthropic_base_url: "https://api.z.ai/api/anthropic",
      default_openai_base_url: "https://api.z.ai/api/paas/v4",
      auth_types: ["passthrough", "api_key", "bearer"],
      thinking_levels: ["off", "high", "max"],
      supports_thinking_mode: false,
      supports_format_mode: true,
      supports_sanitize_empty_tools: false,
      suggested_models: [],
      suggested_test_model: "glm-4.5-air",
      login_flow: null,
    },
    {
      kind: "codex",
      label: "Codex",
      default_anthropic_base_url: null,
      default_openai_base_url: "https://chatgpt.com/backend-api/codex",
      auth_types: [
        "passthrough",
        "api_key",
        "bearer",
        "openai_oauth",
        "codex_auto",
      ],
      thinking_levels: ["off", "minimal", "low", "medium", "high", "xhigh"],
      supports_thinking_mode: false,
      supports_format_mode: false,
      supports_sanitize_empty_tools: false,
      suggested_models: [],
      suggested_test_model: null,
      login_flow: "openai_oauth",
    },
    {
      kind: "minimax",
      label: "MiniMax",
      default_anthropic_base_url: "https://api.minimaxi.com/anthropic",
      default_openai_base_url: "https://api.minimaxi.com/v1",
      auth_types: ["passthrough", "api_key", "bearer"],
      thinking_levels: ["off", "adaptive"],
      supports_thinking_mode: true,
      supports_format_mode: true,
      supports_sanitize_empty_tools: false,
      suggested_models: [],
      suggested_test_model: null,
      login_flow: null,
    },
    {
      kind: "opencode_go",
      label: "OpenCode Go",
      default_anthropic_base_url: "https://opencode.ai/zen/go",
      default_openai_base_url: "https://opencode.ai/zen/go/v1",
      auth_types: ["passthrough", "api_key", "bearer"],
      thinking_levels: [],
      supports_thinking_mode: false,
      supports_format_mode: true,
      supports_sanitize_empty_tools: false,
      suggested_models: [
        { name: "minimax-*", format: "anthropic" },
        { name: "gpt-*", format: "responses" },
      ],
      suggested_test_model: null,
      login_flow: null,
    },
  ],
};

export const anthropicCredential: Schemas["CredentialPayload"] = {
  name: "main-anthropic",
  kind: "anthropic",
  mode: "enabled",
  enabled: true,
  auth: { type: "api_key", value: ANTHROPIC_STORED_VALUE },
  anthropic_base_url: null,
  openai_base_url: null,
  format_mode: null,
  max_concurrent: 4,
};

export const zaiCredential: Schemas["CredentialPayload"] = {
  name: "zai-coder",
  kind: "zai",
  mode: "monitor",
  enabled: true,
  auth: { type: "bearer", value: ZAI_STORED_VALUE },
  anthropic_base_url: "https://api.z.ai/api/anthropic",
  openai_base_url: "https://api.z.ai/api/paas/v4",
};

export const config: Schemas["ConfigPayload"] = {
  port: 8787,
  credentials: [anthropicCredential, zaiCredential],
  models: [
    {
      name: "claude-*",
      strategy: "failover",
      targets: [
        {
          credential: "main-anthropic",
          model: "*",
          thinking_level: "high",
          thinking_force: false,
        },
      ],
    },
  ],
  quota: [],
  affinity: { enabled: true, headers: [] },
};
