import { describe, expect, it } from "vitest";
import { anthropicProvider, kinds } from "./fixtures";
import {
  emptyFormValues,
  formValuesFromProvider,
  type ProviderPayload,
  toProviderPayload,
  validateProviderForm,
} from "./providerModel";

const anthropic = kinds.kinds[0];
const minimax = kinds.kinds[3];

function validNew() {
  return { ...emptyFormValues(anthropic), name: "new-one" };
}

describe("validateProviderForm", () => {
  it("requires a name", () => {
    const errors = validateProviderForm(
      { ...validNew(), name: "  " },
      { existingNames: [], storedAuthType: undefined },
    );
    expect(errors.name).toBe("name is required");
  });

  it("rejects a duplicate name", () => {
    const errors = validateProviderForm(
      { ...validNew(), name: "main-anthropic" },
      { existingNames: ["main-anthropic"], storedAuthType: undefined },
    );
    expect(errors.name).toBe("a provider with this name already exists");
  });

  it("requires a secret for api_key unless the stored one is kept", () => {
    const values = { ...validNew(), authType: "api_key", secret: " " };
    expect(
      validateProviderForm(values, {
        existingNames: [],
        storedAuthType: undefined,
      }).secret,
    ).toBe("auth value is required for api_key and bearer");
    expect(
      validateProviderForm(
        { ...values, secret: "" },
        { existingNames: [], storedAuthType: "api_key" },
      ).secret,
    ).toBeUndefined();
  });

  it.each([
    ["claude-*", "claude-*"],
    ["*=xml", "*=xml"],
    ["=openai", "=openai"],
    ["a=openai, b", "b"],
  ])("rejects model_formats %s", (modelFormats, segment) => {
    const errors = validateProviderForm(
      { ...validNew(), modelFormats },
      { existingNames: [], storedAuthType: undefined },
    );
    expect(errors.modelFormats).toBe(
      `invalid model_formats entry '${segment}': expected <glob>=anthropic|openai|responses`,
    );
  });

  it("accepts valid model_formats, ignoring empty segments and case", () => {
    const errors = validateProviderForm(
      { ...validNew(), modelFormats: "a*=OpenAI,, b=responses ," },
      { existingNames: [], storedAuthType: undefined },
    );
    expect(errors).toEqual({});
  });
});

describe("toProviderPayload", () => {
  it("keeps stored auth after switching auth type away and back with nothing typed", () => {
    const initial = formValuesFromProvider(anthropicProvider, anthropic);
    const switched = { ...initial, authType: "bearer", secret: "" };
    const back = { ...switched, authType: "api_key", secret: "" };
    const { provider, keepStoredAuth } = toProviderPayload(
      back,
      anthropic,
      anthropicProvider,
    );
    expect(keepStoredAuth).toBe(true);
    expect(provider.auth).toEqual({ type: "api_key", value: "" });
  });

  it("never keeps stored auth once the kind changed", () => {
    const zai = kinds.kinds[1];
    const values = {
      ...formValuesFromProvider(anthropicProvider, anthropic),
      kind: "zai",
    };
    const { provider, keepStoredAuth } = toProviderPayload(
      values,
      zai,
      anthropicProvider,
    );
    expect(keepStoredAuth).toBe(false);
    expect(provider.auth).toEqual({ type: "api_key", value: "" });
  });

  it("keeps stored auth and unshown fields when editing untouched", () => {
    const values = formValuesFromProvider(anthropicProvider, anthropic);
    const { provider, keepStoredAuth } = toProviderPayload(
      values,
      anthropic,
      anthropicProvider,
    );
    expect(keepStoredAuth).toBe(true);
    expect(provider).toEqual({
      name: "main-anthropic",
      kind: "anthropic",
      mode: "enabled",
      enabled: true,
      auth: { type: "api_key", value: "" },
      anthropic_base_url: null,
      openai_base_url: null,
      format_mode: null,
      thinking_level: "high",
      thinking_force: false,
      thinking_mode: null,
      sanitize_empty_tools: null,
      model_formats: null,
      max_concurrent: 4,
    });
  });

  it("keeps stored oauth tokens without sending them back", () => {
    const stored: ProviderPayload = {
      ...anthropicProvider,
      auth: {
        type: "anthropic_oauth",
        access_token: "stored-access",
        refresh_token: "stored-refresh",
        expires_at_ms: 42,
      },
    };
    const values = formValuesFromProvider(stored, anthropic);
    const { provider, keepStoredAuth } = toProviderPayload(
      values,
      anthropic,
      stored,
    );
    expect(keepStoredAuth).toBe(true);
    expect(provider.auth).toEqual({
      type: "anthropic_oauth",
      access_token: "",
      refresh_token: "",
      expires_at_ms: 0,
    });
  });

  it("only sends thinking_mode for kinds that support it", () => {
    const values = {
      ...emptyFormValues(minimax),
      name: "mm",
      thinkingMode: "strip_all",
    };
    expect(toProviderPayload(values, minimax).provider.thinking_mode).toBe(
      "strip_all",
    );
    expect(
      toProviderPayload({ ...values, kind: "anthropic" }, anthropic).provider
        .thinking_mode,
    ).toBeNull();
  });

  it("sends empty oauth tokens for a new oauth provider", () => {
    const values = { ...validNew(), authType: "anthropic_oauth" };
    expect(toProviderPayload(values, anthropic).provider.auth).toEqual({
      type: "anthropic_oauth",
      access_token: "",
      refresh_token: "",
      expires_at_ms: 0,
    });
  });
});
