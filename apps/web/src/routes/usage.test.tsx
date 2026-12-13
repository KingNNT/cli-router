import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Summary = components["schemas"]["UsageSummaryResponse"];

const base = {
  cache_creation_tokens: 0,
  cache_read_tokens: 0,
};
const summary: Summary = {
  from_ms: 0,
  to_ms: 1,
  daily: [
    {
      ...base,
      date: "2026-12-10",
      input_tokens: 1000,
      output_tokens: 500,
      cost_usd: 1.5,
      requests: 4,
    },
    {
      ...base,
      date: "2026-12-11",
      input_tokens: 2000,
      output_tokens: 700,
      cost_usd: 2.25,
      requests: 6,
    },
  ],
  models: [
    {
      ...base,
      model: "cheap-big",
      provider: "zai",
      input_tokens: 900_000,
      output_tokens: 100_000,
      cost_usd: 0.5,
      requests: 3,
    },
    {
      ...base,
      model: "pricey-small",
      provider: "anthropic",
      input_tokens: 1000,
      output_tokens: 500,
      cost_usd: 9.99,
      requests: 7,
    },
  ],
};

function setup(body: Summary) {
  const queries: URLSearchParams[] = [];
  const view = renderApp("/ui/usage", {
    "GET /admin/usage/summary": (req) => {
      queries.push(new URL(req.url).searchParams);
      return json<Summary>(body);
    },
  });
  return { queries, user: userEvent.setup(), ...view };
}

const modelOrder = () =>
  screen
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);

describe("Usage screen", () => {
  it("renders totals, the daily chart and the model table", async () => {
    const { queries } = setup(summary);
    expect(await screen.findByTestId("daily-chart")).toBeInTheDocument();
    expect(screen.getByText("$3.75")).toBeInTheDocument();
    expect(screen.getByText("10")).toBeInTheDocument();
    expect(queries[0].get("from")).toMatch(/^\d+$/);
    expect(queries[0].get("to")).toMatch(/^\d+$/);
  });

  it("sorts models by cost (default) and by tokens", async () => {
    const { user } = setup(summary);
    await screen.findByText("pricey-small");
    expect(modelOrder()).toEqual(["pricey-small", "cheap-big"]);

    await user.click(screen.getByRole("button", { name: /Tokens/ }));
    expect(modelOrder()).toEqual(["cheap-big", "pricey-small"]);

    await user.click(screen.getByRole("button", { name: /Cost/ }));
    expect(modelOrder()).toEqual(["pricey-small", "cheap-big"]);
    await user.click(screen.getByRole("button", { name: /Cost/ }));
    expect(modelOrder()).toEqual(["cheap-big", "pricey-small"]);
  });

  it("refetches with a new window when the range changes", async () => {
    const { queries, user } = setup(summary);
    await screen.findByTestId("daily-chart");
    await user.click(screen.getByRole("radio", { name: "All" }));
    expect(screen.getByRole("radio", { name: "All" })).toBeChecked();
    await screen.findByTestId("daily-chart");
    expect(queries.at(-1)?.get("from")).toBe("0");
  });

  it("shows an empty state without usage", async () => {
    setup({ ...summary, daily: [], models: [] });
    expect(
      await screen.findByText(/No usage in this range/),
    ).toBeInTheDocument();
  });
});
