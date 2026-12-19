import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Summary = components["schemas"]["CollectedUsageSummaryResponse"];
type Total = Summary["daily"][number];

const total = (key: string, messages: number, cost: number): Total => ({
  key,
  messages,
  input_tokens: 1000 * messages,
  output_tokens: 100 * messages,
  reasoning_tokens: 0,
  cache_read_tokens: 0,
  cache_write_tokens: 0,
  cost_usd: cost,
});

const summary: Summary = {
  from_ms: 0,
  to_ms: 1,
  daily: [total("2026-12-10", 3, 1.5), total("2026-12-11", 2, 2.25)],
  models: [total("claude-opus-5-5", 4, 3.5), total("gpt-6", 1, 0.25)],
  machines: [
    total("laptop/claude_code", 4, 3.5),
    total("desktop/codex", 1, 0.25),
  ],
};

function setup(body: Summary) {
  const queries: URLSearchParams[] = [];
  const view = renderApp("/ui/local-usage", {
    "GET /admin/collected-usage/summary": (req) => {
      queries.push(new URL(req.url).searchParams);
      return json<Summary>(body);
    },
  });
  return { queries, user: userEvent.setup(), ...view };
}

const firstCells = (table: HTMLElement) =>
  within(table)
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);

describe("Local usage screen", () => {
  it("renders totals and tables from the summary", async () => {
    setup(summary);
    const models = await screen.findByRole("table", { name: "By model" });
    expect(firstCells(models)).toEqual(["claude-opus-5-5", "gpt-6"]);
    expect(
      firstCells(screen.getByRole("table", { name: "By machine" })),
    ).toEqual(["laptop/claude_code", "desktop/codex"]);
    expect(firstCells(screen.getByRole("table", { name: "By day" }))).toEqual([
      "2026-12-11",
      "2026-12-10",
    ]);
    // Totals: 5 messages, $3.75.
    expect(screen.getByText("$3.75")).toBeInTheDocument();
    expect(screen.getByText("5")).toBeInTheDocument();
  });

  it("shows the empty state", async () => {
    setup({ ...summary, daily: [], models: [], machines: [] });
    expect(
      await screen.findByText(/No collected usage in this range/),
    ).toBeInTheDocument();
    expect(screen.getByText(/docs\/collector\.md/)).toBeInTheDocument();
  });

  it("range picker refetches with from_ms", async () => {
    const { queries, user } = setup(summary);
    await screen.findByRole("table", { name: "By model" });
    const first = Number(queries[0].get("from_ms"));
    expect(Number(queries[0].get("to_ms"))).toBeGreaterThan(first);
    await user.click(screen.getByRole("radio", { name: "90 days" }));
    await screen.findByRole("table", { name: "By model" });
    expect(Number(queries.at(-1)?.get("from_ms"))).toBeLessThan(first);
  });
});
