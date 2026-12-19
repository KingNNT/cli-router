import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption } from "@/test/select";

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

const keys: Schemas["ApiKeyPayload"][] = [
  {
    id: 9,
    name: "ci",
    prefix: "abcd1234",
    created_at_ms: 1_700_000_000_000,
    roles: [],
    permissions: [],
  },
];

function setup(total: number, firstPage: Item[] = []) {
  const seen: {
    limit: string | null;
    offset: string | null;
    key: string | null;
  }[] = [];
  const view = renderApp("/ui/requests", {
    "GET /admin/keys": () => json<Schemas["ApiKeyPayload"][]>(keys),
    "GET /admin/requests/recent": (req) => {
      const q = new URL(req.url).searchParams;
      const offset = Number(q.get("offset") ?? 0);
      seen.push({
        limit: q.get("limit"),
        offset: q.get("offset"),
        key: q.get("key"),
      });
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

  it("shows the upstream model when routing rewrote it", async () => {
    setup(2, [
      item(1, { model: "smart", upstream_model: "glm-5" }),
      item(2, { model: "claude-sonnet", upstream_model: "claude-sonnet" }),
    ]);
    expect(await screen.findByText("smart → glm-5")).toBeInTheDocument();
    expect(screen.getByText("claude-sonnet")).toBeInTheDocument();
    expect(screen.queryByText(/claude-sonnet →/)).not.toBeInTheDocument();
  });

  it("pages with limit 50 and offset using total_count", async () => {
    const first = Array.from({ length: 50 }, (_, i) => item(i));
    const { seen, user } = setup(120, first);
    expect(await screen.findByText("Showing 1-50 of 120")).toBeInTheDocument();
    expect(seen[0]).toEqual({ limit: "50", offset: "0", key: null });
    expect(screen.getByRole("button", { name: "Previous" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(
      await screen.findByText("Showing 51-100 of 120"),
    ).toBeInTheDocument();
    expect(seen.at(-1)).toEqual({ limit: "50", offset: "50", key: null });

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

    await chooseOption(user, screen.getByLabelText("Provider"), "zai");
    expect(screen.queryByText("claude-sonnet")).not.toBeInTheDocument();
    expect(screen.getByText("glm-4")).toBeInTheDocument();

    await chooseOption(user, screen.getByLabelText("Status"), "errored");
    expect(screen.queryByText("glm-4")).not.toBeInTheDocument();
    expect(screen.getByText("glm-5")).toBeInTheDocument();

    await chooseOption(user, screen.getByLabelText("Status"), "All statuses");
    await user.type(screen.getByLabelText("Model"), "glm-4");
    expect(screen.queryByText("glm-5")).not.toBeInTheDocument();
    const row = screen.getByText("glm-4").closest("tr");
    expect(row).not.toBeNull();
    expect(within(row as HTMLElement).getByText("boom")).toBeInTheDocument();
  });

  it("opens a request's details from its row", async () => {
    const { user } = setup(1, [
      item(1, {
        model: "smart",
        upstream_model: "glm-5",
        provider: "zai",
        status: "errored",
        error_message: "upstream exploded",
        translation_direction: "anthropic→openai",
        cache_read_tokens: 40,
      }),
    ]);
    await user.click(
      await screen.findByRole("button", { name: "Details for req-1" }),
    );
    const sheet = within(await screen.findByRole("dialog"));
    expect(sheet.getByText("req-1")).toBeInTheDocument();
    expect(sheet.getByText("upstream exploded")).toBeInTheDocument();
    expect(sheet.getByText("glm-5")).toBeInTheDocument();
    expect(sheet.getByText("anthropic→openai")).toBeInTheDocument();
    expect(sheet.getByText("40")).toBeInTheDocument();
  });

  it("clears filters when the page changes", async () => {
    const first = Array.from({ length: 50 }, (_, i) =>
      item(i, { provider: "zai" }),
    );
    const { user } = setup(120, first);
    await screen.findByText("Showing 1-50 of 120");
    await chooseOption(user, screen.getByLabelText("Provider"), "zai");
    await user.click(screen.getByRole("button", { name: "Next" }));
    await screen.findByText("Showing 51-100 of 120");
    expect(screen.getByLabelText("Provider")).toHaveTextContent(
      "All providers",
    );
    expect(screen.getAllByRole("row")).toHaveLength(51);
  });

  it("does not show a stale range while the next page loads", async () => {
    const first = Array.from({ length: 50 }, (_, i) => item(i));
    const { user } = setup(120, first);
    await screen.findByText("Showing 1-50 of 120");
    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(screen.queryByText("Showing 1-50 of 120")).not.toBeInTheDocument();
    await screen.findByText("Showing 51-100 of 120");
  });

  it("moves to the last page when the log shrinks past the offset", async () => {
    let total = 120;
    const offsets: string[] = [];
    const view = renderApp("/ui/requests", {
      "GET /admin/keys": () => json<Schemas["ApiKeyPayload"][]>(keys),
      "GET /admin/requests/recent": (req) => {
        const offset = Number(new URL(req.url).searchParams.get("offset"));
        offsets.push(String(offset));
        const items =
          offset >= total
            ? []
            : Array.from({ length: Math.min(50, total - offset) }, (_, i) =>
                item(offset + i),
              );
        return json<Page>({ items, total_count: total });
      },
    });
    const user = userEvent.setup();
    await screen.findByText("Showing 1-50 of 120");
    await user.click(screen.getByRole("button", { name: "Next" }));
    await user.click(await screen.findByRole("button", { name: "Next" }));
    await screen.findByText("Showing 101-120 of 120");

    total = 60;
    await user.click(screen.getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("Showing 51-60 of 60")).toBeInTheDocument();
    expect(offsets.at(-1)).toBe("50");
    view.unmount();
  });

  it("says so when filters match nothing", async () => {
    const { user } = setup(1, [item(1)]);
    await screen.findByText("claude-sonnet");
    await user.type(screen.getByLabelText("Model"), "nope");
    await waitFor(() =>
      expect(screen.getByText(/No requests match/)).toBeInTheDocument(),
    );
  });

  it("filters by key through ?key=", async () => {
    const { user, seen, router } = setup(1, [item(1)]);
    await screen.findByText("claude-sonnet");
    await chooseOption(user, screen.getByLabelText("Key"), "ci");
    await waitFor(() => expect(seen.at(-1)?.key).toBe("9"));
    expect(router.state.location.search).toEqual({ key: 9 });
  });
});
