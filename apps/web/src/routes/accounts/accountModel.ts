import { z } from "zod";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type CredentialPayload = Schemas["CredentialPayload"];
export type CredentialKindInfo = Schemas["CredentialKindInfo"];
export type AuthPayload = Schemas["AuthPayload"];

export const CREDENTIAL_MODES = ["enabled", "monitor", "disabled"] as const;
export type CredentialMode = (typeof CREDENTIAL_MODES)[number];

export const FORMAT_MODES = ["both", "anthropic", "openai"] as const;
export const THINKING_MODES = ["split_only", "strip_all"] as const;
export const SECRET_AUTH_TYPES = ["api_key", "bearer"];
export const OAUTH_AUTH_TYPES = ["anthropic_oauth", "openai_oauth"];

export type AccountFormValues = {
  name: string;
  kind: string;
  mode: CredentialMode;
  authType: string;
  /** A newly typed secret. Empty means "keep the stored one" when editing. */
  secret: string;
  anthropicBaseUrl: string;
  openaiBaseUrl: string;
  formatMode: string;
  thinkingMode: string;
  sanitizeEmptyTools: boolean;
};

export type AccountFormErrors = Partial<
  Record<keyof AccountFormValues, string>
>;

/** `mode` wins; the legacy `enabled` flag only matters when `mode` is absent. */
export function credentialMode(p: CredentialPayload): CredentialMode {
  const mode = CREDENTIAL_MODES.find((m) => m === p.mode);
  if (mode) return mode;
  return p.enabled === false ? "disabled" : "enabled";
}

export function emptyFormValues(kind: CredentialKindInfo): AccountFormValues {
  return {
    name: "",
    kind: kind.kind,
    mode: "enabled",
    authType: kind.auth_types[0] ?? "passthrough",
    secret: "",
    anthropicBaseUrl: kind.default_anthropic_base_url ?? "",
    openaiBaseUrl: kind.default_openai_base_url ?? "",
    formatMode: "both",
    thinkingMode: "split_only",
    sanitizeEmptyTools: false,
  };
}

export function formValuesFromCredential(
  p: CredentialPayload,
  kind: CredentialKindInfo | undefined,
): AccountFormValues {
  return {
    name: p.name,
    kind: p.kind,
    mode: credentialMode(p),
    authType: p.auth?.type ?? kind?.auth_types[0] ?? "passthrough",
    secret: "",
    anthropicBaseUrl: p.anthropic_base_url ?? "",
    openaiBaseUrl: p.openai_base_url ?? "",
    formatMode: p.format_mode || "both",
    thinkingMode: p.thinking_mode || "split_only",
    sanitizeEmptyTools: p.sanitize_empty_tools ?? false,
  };
}

/**
 * Values after switching to `next` kind: an auth type the new kind doesn't
 * offer falls back to its default, and URL fields still holding the old
 * kind's prefill (or nothing) take the new kind's prefill.
 */
export function switchKind(
  values: AccountFormValues,
  prev: CredentialKindInfo | undefined,
  next: CredentialKindInfo,
): AccountFormValues {
  const reprefill = (current: string, oldDefault?: string | null) =>
    current.trim() === "" || current === (oldDefault ?? "");
  return {
    ...values,
    kind: next.kind,
    authType: next.auth_types.includes(values.authType)
      ? values.authType
      : (next.auth_types[0] ?? "passthrough"),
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
  };
}

type ValidationContext = {
  /** Names already taken (exclude the credential being edited). */
  existingNames: string[];
  /** Type of the stored auth the form may keep (see `keepableStoredAuth`). */
  storedAuthType: string | undefined;
};

function accountFormSchema({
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
          "a credential with this name already exists",
        ),
      authType: z.string(),
      secret: z.string(),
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
    });
}

/** Client-side mirror of `proxy-tui`'s `validate_provider_form`. Empty means valid. */
export function validateAccountForm(
  values: AccountFormValues,
  context: ValidationContext,
): AccountFormErrors {
  const result = accountFormSchema(context).safeParse(values);
  if (result.success) return {};
  const errors: AccountFormErrors = {};
  for (const issue of result.error.issues) {
    const field = issue.path[0] as keyof AccountFormValues;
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
      // Tokens arrive through "Sign in"; until then the credential has none.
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
  values: AccountFormValues,
  stored: CredentialPayload | undefined,
): AuthPayload | undefined {
  return stored && stored.kind === values.kind ? stored.auth : undefined;
}

/**
 * Wire payload for the form. When editing (`stored` given) with the same kind
 * and auth type and no new secret, a blank auth of the stored type is sent
 * with `keepStoredAuth` and the daemon keeps the stored one.
 */
export function toCredentialPayload(
  values: AccountFormValues,
  kind: CredentialKindInfo,
  stored?: CredentialPayload,
): { credential: CredentialPayload; keepStoredAuth: boolean } {
  const keepStoredAuth =
    keepableStoredAuth(values, stored)?.type === values.authType &&
    values.secret === "";
  const credential: CredentialPayload = {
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
    thinking_mode: kind.supports_thinking_mode ? values.thinkingMode : null,
    sanitize_empty_tools: kind.supports_sanitize_empty_tools
      ? values.sanitizeEmptyTools
      : null,
    max_concurrent: stored?.max_concurrent ?? null,
  };
  return { credential, keepStoredAuth };
}
