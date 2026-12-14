import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type QuotaPayload = Schemas["QuotaPayload"];

export const DEFAULT_WARN_PCT = 80;
export const CALENDAR_UNITS = ["minute", "hour", "day"] as const;
export type CalendarUnit = (typeof CALENDAR_UNITS)[number];

export type QuotaDraft = {
  key: number;
  provider: string;
  windowKind: "rolling" | "calendar" | "custom";
  /** Stored window this UI cannot edit; sent back unchanged. */
  rawWindow: string;
  /** Duration like `5h` (s, m, h or d suffix). */
  rolling: string;
  calendar: CalendarUnit;
  maxRequests: string;
  maxInputTokens: string;
  maxOutputTokens: string;
  warnPct: string;
};

let nextKey = 1;

export function newQuota(provider = ""): QuotaDraft {
  return {
    key: nextKey++,
    provider,
    windowKind: "rolling",
    rawWindow: "",
    rolling: "5h",
    calendar: "day",
    maxRequests: "",
    maxInputTokens: "",
    maxOutputTokens: "",
    warnPct: String(DEFAULT_WARN_PCT),
  };
}

const ROLLING_RE = /^\d+[smhd]$/;

const str = (n: number | null | undefined) => (n == null ? "" : String(n));

export function toQuotaDraft(q: QuotaPayload): QuotaDraft {
  const [kind, rest = ""] = q.window.split(/:(.*)/s);
  const calendar = CALENDAR_UNITS.find((u) => u === rest);
  const base = newQuota(q.provider);
  const known =
    (kind === "rolling" && ROLLING_RE.test(rest)) ||
    (kind === "calendar" && calendar !== undefined);
  return {
    ...base,
    windowKind: !known
      ? "custom"
      : kind === "calendar"
        ? "calendar"
        : "rolling",
    rawWindow: q.window,
    rolling: kind === "rolling" && known ? rest : base.rolling,
    calendar: calendar ?? base.calendar,
    maxRequests: str(q.max_requests),
    maxInputTokens: str(q.max_input_tokens),
    maxOutputTokens: str(q.max_output_tokens),
    warnPct: String(q.warn_pct ?? DEFAULT_WARN_PCT),
  };
}

const limit = (s: string) => (s.trim() === "" ? null : Number(s.trim()));

export function toQuotaPayload(d: QuotaDraft): QuotaPayload {
  return {
    provider: d.provider,
    window:
      d.windowKind === "custom"
        ? d.rawWindow
        : d.windowKind === "calendar"
          ? `calendar:${d.calendar}`
          : `rolling:${d.rolling.trim()}`,
    max_requests: limit(d.maxRequests),
    max_input_tokens: limit(d.maxInputTokens),
    max_output_tokens: limit(d.maxOutputTokens),
    warn_pct: d.warnPct.trim() === "" ? DEFAULT_WARN_PCT : Number(d.warnPct),
  };
}

const whole = (s: string) => s.trim() === "" || /^\d+$/.test(s.trim());

/** Convenience checks only; the daemon stays the authority. */
export function validateQuota(d: QuotaDraft): string | undefined {
  if (d.provider === "") return "Choose a credential";
  if (d.windowKind === "rolling" && !ROLLING_RE.test(d.rolling.trim()))
    return "Rolling window must be a number and a unit, e.g. 5h or 7d";
  if (![d.maxRequests, d.maxInputTokens, d.maxOutputTokens].every(whole))
    return "Limits must be whole numbers";
  const warn = d.warnPct.trim();
  if (warn !== "" && !(/^\d+$/.test(warn) && Number(warn) <= 100))
    return "Warn % must be between 0 and 100";
  return undefined;
}
