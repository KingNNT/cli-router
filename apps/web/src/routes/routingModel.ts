import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type RoutingSection = Schemas["RoutingSectionPayload"];
export type Strategy = Schemas["RoutingStrategyPayload"];

export const STRATEGIES: readonly { value: Strategy; label: string }[] = [
  { value: "failover", label: "Failover" },
  { value: "round_robin", label: "Round robin" },
];

export type RuleDraft = {
  key: number;
  model: string;
  provider: string;
  fallback: string[];
  strategy: Strategy;
  priority: string;
};

export type RoutingDraft = {
  rules: RuleDraft[];
  affinityEnabled: boolean;
  /** One header per line. */
  affinityHeaders: string;
  retries: string;
  /** Seconds; empty means no limit. */
  timeout: string;
};

let nextKey = 1;

export function newRule(provider = ""): RuleDraft {
  return {
    key: nextKey++,
    model: "",
    provider,
    fallback: [],
    strategy: "failover",
    priority: "",
  };
}

export function toRoutingDraft(
  config: Pick<Schemas["ConfigPayload"], "routing" | "affinity" | "router">,
): RoutingDraft {
  return {
    rules: (config.routing ?? []).map((r) => ({
      key: nextKey++,
      model: r.match.model ?? "",
      provider: r.provider,
      fallback: r.fallback ?? [],
      strategy: r.strategy ?? "failover",
      priority: r.priority == null ? "" : String(r.priority),
    })),
    affinityEnabled: config.affinity?.enabled ?? false,
    affinityHeaders: (config.affinity?.headers ?? []).join("\n"),
    retries: String(config.router?.num_retries ?? 0),
    timeout:
      config.router?.request_timeout_secs == null
        ? ""
        : String(config.router.request_timeout_secs),
  };
}

export function toRoutingSection(draft: RoutingDraft): RoutingSection {
  return {
    routing: draft.rules.map((r) => {
      const priority = r.priority.trim();
      return {
        match: { model: r.model.trim() },
        provider: r.provider,
        fallback: r.fallback,
        strategy: r.strategy,
        priority: priority === "" ? null : Number(priority),
      };
    }),
    affinity: {
      enabled: draft.affinityEnabled,
      headers: draft.affinityHeaders
        .split("\n")
        .map((h) => h.trim())
        .filter(Boolean),
    },
    router: {
      num_retries: Number(draft.retries.trim() || 0),
      request_timeout_secs:
        draft.timeout.trim() === "" ? null : Number(draft.timeout.trim()),
    },
  };
}

export function moveItem<T>(items: T[], index: number, delta: -1 | 1): T[] {
  const target = index + delta;
  if (target < 0 || target >= items.length) return items;
  const copy = [...items];
  [copy[index], copy[target]] = [copy[target], copy[index]];
  return copy;
}

/** Per-rule error messages (index-aligned), plus section and field errors. */
export type RoutingErrors = {
  section?: string;
  rules: (string | undefined)[];
  retries?: string;
  timeout?: string;
};

export const MAX_RETRIES = 5;
export const MAX_TIMEOUT_SECS = 3600;

function retriesError(value: string) {
  const v = value.trim();
  const n = Number(v);
  return v === "" || (/^\d+$/.test(v) && n <= MAX_RETRIES)
    ? undefined
    : `Retries must be a whole number from 0 to ${MAX_RETRIES}`;
}

function timeoutError(value: string) {
  const v = value.trim();
  const n = Number(v);
  return v === "" || (/^\d+$/.test(v) && n >= 1 && n <= MAX_TIMEOUT_SECS)
    ? undefined
    : `Timeout must be 1 to ${MAX_TIMEOUT_SECS} seconds`;
}

/** Convenience checks only; the daemon stays the authority. */
export function validateRouting(draft: RoutingDraft): RoutingErrors {
  const rules = draft.rules.map((r) => {
    if (r.model.trim() === "") return "Match model is required";
    if (r.provider === "") return "Choose a provider";
    if (r.fallback.includes(r.provider))
      return "Fallback must not contain the primary provider";
    if (r.priority.trim() !== "" && !/^\d+$/.test(r.priority.trim()))
      return "Priority must be a whole number";
    return undefined;
  });
  return {
    section:
      draft.rules.length === 0 ? "Add at least one routing rule" : undefined,
    rules,
    retries: retriesError(draft.retries),
    timeout: timeoutError(draft.timeout),
  };
}

export const hasRoutingErrors = (e: RoutingErrors) =>
  e.section !== undefined ||
  e.retries !== undefined ||
  e.timeout !== undefined ||
  e.rules.some((m) => m !== undefined);
