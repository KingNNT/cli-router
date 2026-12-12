import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Schemas = components["schemas"];
type Item = Schemas["RecentRequestItem"];
type Page = Schemas["RecentRequestsResponse"];

const item = (n: number, over: Partial<Item> = {}): Item => ({
  id: `req-${n}`,
  model: "claude-sonnet",
  provider: "anthropic",
  status: "completed",
  started_at_ms: 1_700_000_000_000 + n * 1000,
  input_tokens: 1200,
  output_tokens: 300,
  cost_usd: 0.0123,
  ...over,
});

function setup(total: number, firstPage: Item[] = []) {
  const seen: { limit: string | null; offset: string | null }[] = [];
  const view = renderApp("/ui/requests", {
    "GET /admin/requests/recent": (req) => {
      const q = new URL(req.url).searchParams;
      const offset = Number(q.get("offset") ?? 0);
      seen.push({ limit: q.get("limit"), offset: q.get("offset") });
      const items =
        offset === 0
          ? firstPage
          : Array.from({ length: Math.min(50, total - offset) }, (_, i) =>
              item(offset + i),
            );
      return json<Page>({ items, total_count: total });
    },
  });
  return { seen, user: userEvent.setup(), ...view };
}

describe("Requests screen", () => {
  it("shows an empty state when nothing was logged", async () => {
    setup(0);
    expect(await screen.findByText(/No requests yet/)).toBeInTheDocument();
  });

  it("pages with limit 50 and offset using total_count", async () => {
    const first = Array.from({ length: 50 }, (_, i) => item(i));
    const { seen, user } = setup(120, first);
    expect(await screen.findByText("Showing 1-50 of 120")).toBeInTheDocument();
    expect(seen[0]).toEqual({ limit: "50", offset: "0" });
    expect(screen.getByRole("button", { name: "Previous" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(
      await screen.findByText("Showing 51-100 of 120"),
    ).toBeInTheDocument();
    expect(seen.at(-1)).toEqual({ limit: "50", offset: "50" });

    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(
      await screen.findByText("Showing 101-120 of 120"),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Next" })).toBeDisabled();
  });

  it("filters the loaded page by provider, model and status", async () => {
    const rows = [
      item(1, { provider: "anthropic", model: "claude-sonnet" }),
      item(2, { provider: "zai", model: "glm-5", status: "errored" }),
      item(3, { provider: "zai", model: "glm-4", error_message: "boom" }),
    ];
    const { user } = setup(3, rows);
    expect(await screen.findByText("glm-5")).toBeInTheDocument();
    expect(screen.getByText(/filters this page/i)).toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("Provider"), "zai");
    expect(screen.queryByText("claude-sonnet")).not.toBeInTheDocument();
    expect(screen.getByText("glm-4")).toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("Status"), "errored");
    expect(screen.queryByText("glm-4")).not.toBeInTheDocument();
    expect(screen.getByText("glm-5")).toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("Status"), "");
    await user.type(screen.getByLabelText("Model"), "glm-4");
    expect(screen.queryByText("glm-5")).not.toBeInTheDocument();
    const row = screen.getByText("glm-4").closest("tr");
    expect(row).not.toBeNull();
    expect(within(row as HTMLElement).getByText("boom")).toBeInTheDocument();
  });

  it("says so when filters match nothing", async () => {
    const { user } = setup(1, [item(1)]);
    await screen.findByText("claude-sonnet");
    await user.type(screen.getByLabelText("Model"), "nope");
    await waitFor(() =>
      expect(screen.getByText(/No requests match/)).toBeInTheDocument(),
    );
  });
});
