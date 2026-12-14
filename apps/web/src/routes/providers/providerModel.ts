import { z } from "zod";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type ProviderPayload = Schemas["ProviderPayload"];
export type ProviderKindInfo = Schemas["ProviderKindInfo"];
export type AuthPayload = Schemas["AuthPayload"];

export const PROVIDER_MODES = ["enabled", "monitor", "disabled"] as const;
export type ProviderMode = (typeof PROVIDER_MODES)[number];

export const FORMAT_MODES = ["both", "anthropic", "openai"] as const;
export const THINKING_MODES = ["split_only", "strip_all"] as const;
export const SECRET_AUTH_TYPES = ["api_key", "bearer"];
export const OAUTH_AUTH_TYPES = ["anthropic_oauth", "openai_oauth"];

export type ProviderFormValues = {
  name: string;
  kind: string;
  mode: ProviderMode;
  authType: string;
  /** A newly typed secret. Empty means "keep the stored one" when editing. */
  secret: string;
  anthropicBaseUrl: string;
  openaiBaseUrl: string;
  formatMode: string;
  thinkingLevel: string;
  thinkingForce: boolean;
  thinkingMode: string;
  sanitizeEmptyTools: boolean;
  modelFormats: string;
};

export type ProviderFormErrors = Partial<
  Record<keyof ProviderFormValues, string>
>;

/** `mode` wins; the legacy `enabled` flag only matters when `mode` is absent. */
export function providerMode(p: ProviderPayload): ProviderMode {
  const mode = PROVIDER_MODES.find((m) => m === p.mode);
  if (mode) return mode;
  return p.enabled === false ? "disabled" : "enabled";
}

export function emptyFormValues(kind: ProviderKindInfo): ProviderFormValues {
  return {
    name: "",
    kind: kind.kind,
    mode: "enabled",
    authType: kind.auth_types[0] ?? "passthrough",
    secret: "",
    anthropicBaseUrl: kind.default_anthropic_base_url ?? "",
    openaiBaseUrl: kind.default_openai_base_url ?? "",
    formatMode: "both",
    thinkingLevel: "unset",
    thinkingForce: false,
    thinkingMode: "split_only",
    sanitizeEmptyTools: false,
    modelFormats: kind.preset_model_formats ?? "",
  };
}

export function formValuesFromProvider(
  p: ProviderPayload,
  kind: ProviderKindInfo | undefined,
): ProviderFormValues {
  return {
    name: p.name,
    kind: p.kind,
    mode: providerMode(p),
    authType: p.auth?.type ?? kind?.auth_types[0] ?? "passthrough",
    secret: "",
    anthropicBaseUrl: p.anthropic_base_url ?? "",
    openaiBaseUrl: p.openai_base_url ?? "",
    formatMode: p.format_mode || "both",
    thinkingLevel: p.thinking_level || "unset",
    thinkingForce: p.thinking_force ?? false,
    thinkingMode: p.thinking_mode || "split_only",
    sanitizeEmptyTools: p.sanitize_empty_tools ?? false,
    modelFormats: p.model_formats ?? "",
  };
}

/**
 * Values after switching to `next` kind: options the new kind doesn't offer
 * fall back to defaults, and URL / model-format fields still holding the old
 * kind's prefill (or nothing) take the new kind's prefill.
 */
export function switchKind(
  values: ProviderFormValues,
  prev: ProviderKindInfo | undefined,
  next: ProviderKindInfo,
): ProviderFormValues {
  const reprefill = (current: string, oldDefault?: string | null) =>
    current.trim() === "" || current === (oldDefault ?? "");
  return {
    ...values,
    kind: next.kind,
    authType: next.auth_types.includes(values.authType)
      ? values.authType
      : (next.auth_types[0] ?? "passthrough"),
    thinkingLevel: next.thinking_levels.includes(values.thinkingLevel)
      ? values.thinkingLevel
      : "unset",
    anthropicBaseUrl: reprefill(
      values.anthropicBaseUrl,
      prev?.default_anthropic_base_url,
    )
      ? (next.default_anthropic_base_url ?? "")
      : values.anthropicBaseUrl,
    openaiBaseUrl: reprefill(
      values.openaiBaseUrl,
      prev?.default_openai_base_url,
    )
      ? (next.default_openai_base_url ?? "")
      : values.openaiBaseUrl,
    modelFormats: reprefill(values.modelFormats, prev?.preset_model_formats)
      ? (next.preset_model_formats ?? "")
      : values.modelFormats,
  };
}

/** Same shape pre-check as `proxy-tui`'s `check_model_formats`; the daemon validates globs. */
function badModelFormatsSegment(rules: string): string | undefined {
  for (const raw of rules.split(",")) {
    const segment = raw.trim();
    if (!segment) continue;
    const eq = segment.indexOf("=");
    if (eq < 0) return segment;
    const glob = segment.slice(0, eq).trim();
    const format = segment
      .slice(eq + 1)
      .trim()
      .toLowerCase();
    if (!glob || !["anthropic", "openai", "responses"].includes(format)) {
      return segment;
    }
  }
  return undefined;
}

type ValidationContext = {
  /** Names already taken (exclude the provider being edited). */
  existingNames: string[];
  /** Type of the stored auth the form may keep (see `keepableStoredAuth`). */
  storedAuthType: string | undefined;
};

function providerFormSchema({
  existingNames,
  storedAuthType,
}: ValidationContext) {
  return z
    .object({
      name: z
        .string()
        .trim()
        .min(1, "name is required")
        .regex(
          /^[A-Za-z0-9_-]+$/,
          "name may contain only letters, digits, '-' and '_'",
        )
        .refine(
          (name) => !existingNames.includes(name),
          "a provider with this name already exists",
        ),
      authType: z.string(),
      secret: z.string(),
      modelFormats: z.string(),
    })
    .superRefine((v, ctx) => {
      const keepsStored = v.authType === storedAuthType && v.secret === "";
      if (
        SECRET_AUTH_TYPES.includes(v.authType) &&
        !keepsStored &&
        v.secret.trim() === ""
      ) {
        ctx.addIssue({
          code: "custom",
          path: ["secret"],
          message: "auth value is required for api_key and bearer",
        });
      }
      const bad = badModelFormatsSegment(v.modelFormats);
      if (bad !== undefined) {
        ctx.addIssue({
          code: "custom",
          path: ["modelFormats"],
          message: `invalid model_formats entry '${bad}': expected <glob>=anthropic|openai|responses`,
        });
      }
    });
}

/** Client-side mirror of `proxy-tui`'s `validate_provider_form`. Empty means valid. */
export function validateProviderForm(
  values: ProviderFormValues,
  context: ValidationContext,
): ProviderFormErrors {
  const result = providerFormSchema(context).safeParse(values);
  if (result.success) return {};
  const errors: ProviderFormErrors = {};
  for (const issue of result.error.issues) {
    const field = issue.path[0] as keyof ProviderFormValues;
    errors[field] ??= issue.message;
  }
  return errors;
}

function buildAuth(authType: string, secret: string): AuthPayload {
  switch (authType) {
    case "api_key":
    case "bearer":
      return { type: authType, value: secret.trim() };
    case "anthropic_oauth":
    case "openai_oauth":
      // Tokens arrive through "Sign in"; until then the provider has none.
      return {
        type: authType,
        access_token: "",
        refresh_token: "",
        expires_at_ms: 0,
      };
    case "codex_auto":
      return { type: "codex_auto" };
    default:
      return { type: "passthrough" };
  }
}

/**
 * `auth` with its secrets blanked: same serde variant, no stored value. Sent
 * with `keep_stored_auth: true`, the daemon keeps the stored auth, so secrets
 * never travel back to it.
 */
export function blankAuth(auth: AuthPayload): AuthPayload {
  return buildAuth(auth.type, "");
}

const orNull = (s: string) => s.trim() || null;

/**
 * The stored auth the form may keep: only while the kind is unchanged, so
 * credentials for one upstream are never sent to another.
 */
export function keepableStoredAuth(
  values: ProviderFormValues,
  stored: ProviderPayload | undefined,
): AuthPayload | undefined {
  return stored && stored.kind === values.kind ? stored.auth : undefined;
}

/**
 * Wire payload for the form. When editing (`stored` given) with the same kind
 * and auth type and no new secret, a blank auth of the stored type is sent
 * with `keepStoredAuth` and the daemon keeps the stored one.
 */
export function toProviderPayload(
  values: ProviderFormValues,
  kind: ProviderKindInfo,
  stored?: ProviderPayload,
): { provider: ProviderPayload; keepStoredAuth: boolean } {
  const keepStoredAuth =
    keepableStoredAuth(values, stored)?.type === values.authType &&
    values.secret === "";
  const provider: ProviderPayload = {
    name: values.name.trim(),
    kind: values.kind,
    mode: values.mode,
    enabled: values.mode !== "disabled",
    auth: buildAuth(values.authType, keepStoredAuth ? "" : values.secret),
    anthropic_base_url: orNull(values.anthropicBaseUrl),
    openai_base_url: orNull(values.openaiBaseUrl),
    format_mode:
      kind.supports_format_mode && values.formatMode !== "both"
        ? values.formatMode
        : null,
    thinking_level:
      values.thinkingLevel === "unset" ? null : values.thinkingLevel,
    thinking_force: values.thinkingForce,
    thinking_mode: kind.supports_thinking_mode ? values.thinkingMode : null,
    sanitize_empty_tools: kind.supports_sanitize_empty_tools
      ? values.sanitizeEmptyTools
      : null,
    model_formats: orNull(values.modelFormats),
    max_concurrent: stored?.max_concurrent ?? null,
  };
  return { provider, keepStoredAuth };
}
