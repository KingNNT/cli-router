import type { components } from "@/api/schema";
import { type CredentialMode, credentialMode } from "./accounts/accountModel";

type Schemas = components["schemas"];
export type ModelsSection = Schemas["ModelsSectionPayload"];
export type Strategy = Schemas["RoutingStrategyPayload"];
type CredentialPayload = Schemas["CredentialPayload"];
type CredentialKindInfo = Schemas["CredentialKindInfo"];

export const STRATEGIES: readonly { value: Strategy; label: string }[] = [
  { value: "failover", label: "Failover" },
  { value: "round_robin", label: "Round robin" },
];

/** `""` lets the credential's URLs and format mode decide. */
export const FORMATS: readonly { value: string; label: string }[] = [
  { value: "", label: "Default" },
  { value: "anthropic", label: "Anthropic" },
  { value: "openai", label: "OpenAI chat" },
  { value: "responses", label: "OpenAI Responses" },
];

export const UNSET_LEVEL = "unset";

export type TargetDraft = {
  key: number;
  credential: string;
  /** Upstream model; `*` passes the client's requested name through. */
  model: string;
  thinkingLevel: string;
  thinkingForce: boolean;
  format: string;
};

export type ModelDraft = {
  key: number;
  /** Exact name or a glob such as `minimax-*`. */
  name: string;
  strategy: Strategy;
  targets: TargetDraft[];
};

let nextKey = 1;

export function newTarget(credential = ""): TargetDraft {
  return {
    key: nextKey++,
    credential,
    model: "",
    thinkingLevel: UNSET_LEVEL,
    thinkingForce: false,
    format: "",
  };
}

export function newModel(credential = ""): ModelDraft {
  return {
    key: nextKey++,
    name: "",
    strategy: "failover",
    targets: [newTarget(credential)],
  };
}

/** A model entry from one of the kind's `suggested_models`, pass-through to `credential`. */
export function modelFromSuggestion(
  suggestion: Schemas["SuggestedModel"],
  credential: string,
): ModelDraft {
  return {
    key: nextKey++,
    name: suggestion.name,
    strategy: "failover",
    targets: [
      { ...newTarget(credential), model: "*", format: suggestion.format },
    ],
  };
}

export function toModelsDraft(
  config: Pick<Schemas["ConfigPayload"], "models">,
): ModelDraft[] {
  return (config.models ?? []).map((m) => ({
    key: nextKey++,
    name: m.name,
    strategy: m.strategy ?? "failover",
    targets: m.targets.map((t) => ({
      key: nextKey++,
      credential: t.credential,
      model: t.model,
      thinkingLevel: t.thinking_level || UNSET_LEVEL,
      thinkingForce: t.thinking_force ?? false,
      format: t.format ?? "",
    })),
  }));
}

export function toModelsSection(draft: ModelDraft[]): ModelsSection {
  return {
    models: draft.map((m) => ({
      name: m.name.trim(),
      strategy: m.strategy,
      targets: m.targets.map((t) => ({
        credential: t.credential,
        model: t.model.trim(),
        thinking_level:
          t.thinkingLevel === UNSET_LEVEL ? null : t.thinkingLevel,
        thinking_force:
          t.thinkingLevel === UNSET_LEVEL ? false : t.thinkingForce,
        format: t.format === "" ? null : t.format,
      })),
    })),
  };
}

export function moveItem<T>(items: T[], index: number, delta: -1 | 1): T[] {
  const target = index + delta;
  if (target < 0 || target >= items.length) return items;
  const copy = [...items];
  [copy[index], copy[target]] = [copy[target], copy[index]];
  return copy;
}

/** Levels a target on `kind` may pick, besides `unset`. */
export function levelsFor(kind: CredentialKindInfo | undefined): string[] {
  return kind?.thinking_levels ?? [];
}

export type ModelContext = {
  credentials: readonly CredentialPayload[];
  kinds: readonly CredentialKindInfo[];
};

const kindOf = (
  { credentials, kinds }: ModelContext,
  credential: string,
): CredentialKindInfo | undefined => {
  const kind = credentials.find((c) => c.name === credential)?.kind;
  return kinds.find((k) => k.kind === kind);
};

/** Credentials a target may name: every one that is not disabled. */
export function selectableCredentials(
  credentials: readonly CredentialPayload[],
): string[] {
  const disabled: CredentialMode = "disabled";
  return credentials
    .filter((c) => credentialMode(c) !== disabled)
    .map((c) => c.name);
}

/** Target after switching credential: a thinking level the new kind lacks resets. */
export function withCredential(
  target: TargetDraft,
  credential: string,
  context: ModelContext,
): TargetDraft {
  const levels = levelsFor(kindOf(context, credential));
  const keepsLevel =
    target.thinkingLevel === UNSET_LEVEL ||
    levels.includes(target.thinkingLevel);
  return {
    ...target,
    credential,
    ...(keepsLevel ? {} : { thinkingLevel: UNSET_LEVEL, thinkingForce: false }),
  };
}

/**
 * Per-model error messages (index-aligned). Convenience checks mirroring
 * the daemon's `validate_model_list`; the daemon stays the authority.
 */
export function validateModels(
  draft: ModelDraft[],
  context: ModelContext,
): (string | undefined)[] {
  const names = draft.map((m) => m.name.trim());
  return draft.map((m, i) => {
    const name = names[i];
    if (name === "") return "Name is required";
    if (/\s/.test(name)) return "Name must not contain spaces";
    if (names.indexOf(name) !== i) return "Name is already used";
    if (m.targets.length === 0) return "Add at least one target";
    for (const [t, target] of m.targets.entries()) {
      const at = `Target ${t + 1}`;
      if (target.credential === "") return `${at}: choose a credential`;
      const credential = context.credentials.find(
        (c) => c.name === target.credential,
      );
      if (!credential) {
        return `${at}: credential '${target.credential}' does not exist`;
      }
      if (credentialMode(credential) === "disabled") {
        return `${at}: credential '${target.credential}' is disabled`;
      }
      if (target.model.trim() === "") {
        return `${at}: enter an upstream model (or * to pass the client's through)`;
      }
      if (
        target.thinkingLevel !== UNSET_LEVEL &&
        !levelsFor(kindOf(context, target.credential)).includes(
          target.thinkingLevel,
        )
      ) {
        return `${at}: thinking level '${target.thinkingLevel}' is not offered by '${target.credential}'`;
      }
    }
    return undefined;
  });
}
