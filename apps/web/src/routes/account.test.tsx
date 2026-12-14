import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Schemas = components["schemas"];
type Account = Schemas["AccountUsageResponse"];
type Quotas = Schemas["QuotaStatusListDto"];

const metric = (
  over: Partial<Schemas["QuotaMetricDto"]> = {},
): Schemas["QuotaMetricDto"] => ({
  used: 0,
  pct: 0,
  state: "unconfigured",
  ...over,
});

const account: Account = {
  providers: [
    {
      provider: "claude-main",
      status: "available",
      plan: "max",
      monthly_cost_usd: 42.5,
      windows: [
        {
          label: "5h",
          used_pct: 63.5,
          used: 635,
          limit: 1000,
          resets_at_ms: Date.now() + 9_030_000,
          sub_items: [],
        },
        {
          label: "Balance",
          used_pct: 0,
          is_balance_info: true,
          sub_items: [{ label: "CNY 12.00", used: 0 }],
        },
      ],
      model_usage: {
        period_start_ms: 0,
        period_end_ms: 1,
        total_calls: 12,
        total_tokens: 34_000,
        model_breakdown: [
          { model: "claude-opus", calls: 5, tokens: 20_000, cost_usd: 3.1 },
          { model: "claude-haiku", calls: 7, tokens: 14_000, cost_usd: 0.4 },
        ],
      },
    },
    {
      provider: "zai-broken",
      status: "error",
      error_message: "401 from upstream",
      windows: [],
    },
    { provider: "plain", status: "not_supported", windows: [] },
  ],
};

const quotas: Quotas = {
  quotas: [
    {
      provider: "claude-main",
      window: "rolling:5h",
      window_resets_in_ms: 3_600_000,
      requests: metric({ used: 90, max: 100, pct: 90, state: "warn" }),
      input_tokens: metric({ used: 10, max: 100, pct: 10, state: "ok" }),
      output_tokens: metric({
        used: 120,
        max: 100,
        pct: 120,
        state: "rejecting",
      }),
    },
  ],
};

function setup(a: Account, q: Quotas) {
  return renderApp("/ui/account", {
    "GET /admin/account/usage": () => json<Account>(a),
    "GET /admin/quota/status": () => json<Quotas>(q),
  });
}

describe("Account screen", () => {
  it("renders one card per provider with windows and model breakdown", async () => {
    setup(account, quotas);
    const card = await screen.findByRole("article", { name: "claude-main" });
    expect(within(card).getByText("Max")).toBeInTheDocument();
    expect(within(card).getByText("5h")).toBeInTheDocument();
    expect(within(card).getByText("63.5%")).toBeInTheDocument();
    expect(within(card).getByText(/resets in 2h 30m/)).toBeInTheDocument();
    expect(within(card).getByText("$42.50")).toBeInTheDocument();
    expect(within(card).getByText("CNY 12.00")).toBeInTheDocument();
    expect(within(card).getByText("claude-opus")).toBeInTheDocument();
    expect(within(card).getByText("20.0K")).toBeInTheDocument();
    expect(within(card).getByText("$3.10")).toBeInTheDocument();
    expect(screen.getAllByRole("article")).toHaveLength(3);
  });

  it("shows a provider's error and unsupported state", async () => {
    setup(account, quotas);
    const broken = await screen.findByRole("article", { name: "zai-broken" });
    expect(within(broken).getByText(/401 from upstream/)).toBeInTheDocument();
    const plain = screen.getByRole("article", { name: "plain" });
    expect(within(plain).getByText(/No account usage/)).toBeInTheDocument();
  });

  it("shows quota metrics with warn and exceeded states", async () => {
    setup(account, quotas);
    const row = await screen.findByRole("group", {
      name: "claude-main rolling:5h",
    });
    expect(within(row).getByText("Warning")).toBeInTheDocument();
    expect(within(row).getByText("Exceeded")).toBeInTheDocument();
    expect(within(row).getByText("OK")).toBeInTheDocument();
    expect(within(row).getByText("90 / 100")).toBeInTheDocument();
    expect(within(row).getByText(/resets in 1h 0m/)).toBeInTheDocument();
  });

  it("shows empty states", async () => {
    setup({ providers: [] }, { quotas: [] });
    expect(
      await screen.findByText(/No providers with account usage/),
    ).toBeInTheDocument();
    expect(screen.getByText(/No quota rules configured/)).toBeInTheDocument();
  });
});
