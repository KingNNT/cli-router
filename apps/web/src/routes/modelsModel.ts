import type { components } from "@/api/schema";
import type { Strategy } from "./routingModel";

type Schemas = components["schemas"];
export type ModelsSection = Schemas["ModelsSectionPayload"];

export type TargetDraft = { key: number; provider: string; model: string };

export type AliasDraft = {
  key: number;
  name: string;
  strategy: Strategy;
  targets: TargetDraft[];
};

let nextKey = 1;

export function newTarget(provider = ""): TargetDraft {
  return { key: nextKey++, provider, model: "" };
}

export function newAlias(provider = ""): AliasDraft {
  return {
    key: nextKey++,
    name: "",
    strategy: "failover",
    targets: [newTarget(provider)],
  };
}

export function toModelsDraft(
  config: Pick<Schemas["ConfigPayload"], "models">,
): AliasDraft[] {
  return (config.models ?? []).map((m) => ({
    key: nextKey++,
    name: m.name,
    strategy: m.strategy ?? "failover",
    targets: m.targets.map((t) => ({
      key: nextKey++,
      provider: t.provider,
      model: t.model,
    })),
  }));
}

export function toModelsSection(draft: AliasDraft[]): ModelsSection {
  return {
    models: draft.map((a) => ({
      name: a.name.trim(),
      strategy: a.strategy,
      targets: a.targets.map((t) => ({
        provider: t.provider,
        model: t.model.trim(),
      })),
    })),
  };
}

/** Convenience checks only; the daemon stays the authority. */
export function validateModels(draft: AliasDraft[]): (string | undefined)[] {
  const names = draft.map((a) => a.name.trim());
  return draft.map((a, i) => {
    const name = names[i];
    if (name === "") return "Name is required";
    if (/\s/.test(name)) return "Name must not contain spaces";
    if (names.indexOf(name) !== i) return "Name is already used";
    if (a.targets.length === 0) return "Add at least one target";
    const bad = a.targets.findIndex(
      (t) => t.provider === "" || t.model.trim() === "",
    );
    if (bad >= 0) return `Target ${bad + 1}: choose a provider and a model`;
    return undefined;
  });
}
