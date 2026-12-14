import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption, optionTexts } from "@/test/select";
import { config, kinds } from "./providers/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Section = Schemas["RoutingSectionPayload"];

const twoRules: ConfigPayload = {
  ...config,
  routing: [
    { match: { model: "claude-*" }, provider: "main-anthropic" },
    {
      match: { model: "glm-*" },
      provider: "zai-coder",
      fallback: ["main-anthropic"],
      strategy: "round_robin",
      priority: 2,
    },
  ],
  affinity: { enabled: false, headers: ["x-session"] },
};

function setup(
  current: ConfigPayload,
  put: (req: Request) => Response | Promise<Response> = () => json(current),
) {
  const user = userEvent.setup();
  const bodies: Section[] = [];
  const view = renderApp("/ui/routing", {
    "GET /admin/config": () => json<ConfigPayload>(current),
    "PUT /admin/routing": async (req) => {
      bodies.push((await req.clone().json()) as Section);
      return put(req);
    },
    "GET /admin/provider-kinds": () =>
      json<Schemas["ProviderKindsResponse"]>(kinds),
  });
  return { user, bodies, ...view };
}

const save = () => screen.getByRole("button", { name: "Save" });

describe("Routing screen", () => {
  it("lists the rules and affinity from the config", async () => {
    setup(twoRules);
    expect(await screen.findByLabelText("Match model, rule 1")).toHaveValue(
      "claude-*",
    );
    expect(screen.getByLabelText("Match model, rule 2")).toHaveValue("glm-*");
    expect(screen.getByLabelText("Provider, rule 2")).toHaveTextContent(
      "zai-coder",
    );
    expect(screen.getByLabelText("Strategy, rule 2")).toHaveTextContent(
      "Round robin",
    );
    expect(screen.getByLabelText("Priority, rule 2")).toHaveValue("2");
    expect(screen.getByLabelText("Affinity headers")).toHaveValue("x-session");
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("offers only existing providers for provider and fallback", async () => {
    const { user } = setup(twoRules);
    const provider = await screen.findByLabelText("Provider, rule 1");
    expect(await optionTexts(user, provider)).toEqual([
      "main-anthropic",
      "zai-coder",
    ]);
    expect(
      await optionTexts(user, screen.getByLabelText("Add fallback, rule 1")),
    ).toEqual(["zai-coder"]);
  });

  it("adds a rule and saves the whole section", async () => {
    const { user, bodies } = setup(twoRules);
    await screen.findByLabelText("Match model, rule 1");

    await user.click(screen.getByRole("button", { name: "Add rule" }));
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    await user.type(screen.getByLabelText("Match model, rule 3"), "gpt-*");
    await chooseOption(
      user,
      screen.getByLabelText("Provider, rule 3"),
      "zai-coder",
    );
    await chooseOption(
      user,
      screen.getByLabelText("Add fallback, rule 3"),
      "main-anthropic",
    );
    await chooseOption(
      user,
      screen.getByLabelText("Strategy, rule 3"),
      "Round robin",
    );
    await user.click(screen.getByLabelText("Sticky sessions"));
    await user.type(screen.getByLabelText("Affinity headers"), "\nx-other");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      routing: [
        {
          match: { model: "claude-*" },
          provider: "main-anthropic",
          fallback: [],
          strategy: "failover",
          priority: null,
        },
        {
          match: { model: "glm-*" },
          provider: "zai-coder",
          fallback: ["main-anthropic"],
          strategy: "round_robin",
          priority: 2,
        },
        {
          match: { model: "gpt-*" },
          provider: "zai-coder",
          fallback: ["main-anthropic"],
          strategy: "round_robin",
          priority: null,
        },
      ],
      affinity: { enabled: true, headers: ["x-session", "x-other"] },
      router: { num_retries: 0, request_timeout_secs: null },
    });
    await waitFor(() =>
      expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument(),
    );
    expect(await screen.findByText("Routing saved")).toBeInTheDocument();
  });

  it("edits retries and the request timeout", async () => {
    const { user, bodies } = setup({
      ...twoRules,
      router: { num_retries: 1, request_timeout_secs: 60 },
    });
    const retries = await screen.findByLabelText("Retries");
    expect(retries).toHaveValue("1");
    expect(screen.getByLabelText("Request timeout (seconds)")).toHaveValue(
      "60",
    );

    await user.clear(retries);
    await user.type(retries, "3");
    await user.clear(screen.getByLabelText("Request timeout (seconds)"));
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].router).toEqual({
      num_retries: 3,
      request_timeout_secs: null,
    });
  });

  it.each([
    ["Retries", "6", "Retries must be a whole number from 0 to 5"],
    ["Request timeout (seconds)", "0", "Timeout must be 1 to 3600 seconds"],
  ])("rejects %s = %s", async (label, value, message) => {
    const { user, bodies } = setup(twoRules);
    const input = await screen.findByLabelText(label);
    await user.clear(input);
    await user.type(input, value);
    await user.click(save());
    expect(await screen.findByText(message)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("reorders and deletes rules", async () => {
    const { user, bodies } = setup(twoRules);
    await screen.findByLabelText("Match model, rule 1");
    expect(
      screen.getByRole("button", { name: "Move rule 1 up" }),
    ).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Move rule 2 up" }));
    expect(screen.getByLabelText("Match model, rule 1")).toHaveValue("glm-*");
    expect(screen.getByLabelText("Match model, rule 2")).toHaveValue(
      "claude-*",
    );

    await user.click(screen.getByRole("button", { name: "Delete rule 2" }));
    expect(screen.queryByLabelText("Match model, rule 2")).toBeNull();
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].routing.map((r) => r.match.model)).toEqual(["glm-*"]);
  });

  it("removes a fallback chip", async () => {
    const { user, bodies } = setup(twoRules);
    await screen.findByLabelText("Match model, rule 2");
    await user.click(
      screen.getByRole("button", { name: "Remove fallback main-anthropic" }),
    );
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].routing[1].fallback).toEqual([]);
  });

  it("keeps the edits and shows the message when the server answers 400", async () => {
    const { user, bodies } = setup(twoRules, () =>
      json<Schemas["ErrorEnvelope"]>(
        { error: { type: "invalid_request", message: "invalid glob: [" } },
        { status: 400 },
      ),
    );
    const input = await screen.findByLabelText("Match model, rule 1");
    await user.clear(input);
    await user.type(input, "[[");
    await user.click(save());

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "invalid glob: [",
    );
    expect(await screen.findByText("Routing not saved")).toBeInTheDocument();
    expect(bodies).toHaveLength(1);
    expect(screen.getByLabelText("Match model, rule 1")).toHaveValue("[");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });

  it("does not send an invalid section", async () => {
    const { user, bodies } = setup(twoRules);
    const input = await screen.findByLabelText("Match model, rule 1");
    await user.clear(input);
    await user.click(save());
    expect(await screen.findByText("Match model is required")).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("asks before navigating away with unsaved changes", async () => {
    const { user, router } = setup(twoRules);
    const input = await screen.findByLabelText("Match model, rule 1");
    await user.type(input, "x");

    await user.click(screen.getByRole("link", { name: "Quota" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(router.state.location.pathname).toBe("/routing");

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByLabelText("Match model, rule 1")).toHaveValue(
      "claude-*x",
    );

    await user.click(screen.getByRole("link", { name: "Quota" }));
    await user.click(
      await within(await screen.findByRole("alertdialog")).findByRole(
        "button",
        { name: "Discard changes" },
      ),
    );
    await waitFor(() => expect(router.state.location.pathname).toBe("/quota"));
  });

  it("navigates freely when nothing changed", async () => {
    const { user, router } = setup(twoRules);
    await screen.findByLabelText("Match model, rule 1");
    await user.click(screen.getByRole("link", { name: "Providers" }));
    await waitFor(() =>
      expect(router.state.location.pathname).toBe("/providers"),
    );
  });

  it("does not block navigation after a successful save", async () => {
    let stored = twoRules;
    const user = userEvent.setup();
    const view = renderApp("/ui/routing", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "PUT /admin/routing": async (req) => {
        const body = (await req.json()) as Section;
        stored = { ...stored, ...body, router: body.router ?? stored.router };
        return json<ConfigPayload>(stored);
      },
      "GET /admin/status": () => json({}),
    });
    const input = await screen.findByLabelText("Match model, rule 1");
    await user.type(input, "x");
    await user.click(save());
    await waitFor(() =>
      expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument(),
    );

    await user.click(screen.getByRole("link", { name: "Status" }));
    await waitFor(() =>
      expect(view.router.state.location.pathname).toBe("/status"),
    );
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("keeps edits made while the save is in flight", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let stored = twoRules;
    const user = userEvent.setup();
    renderApp("/ui/routing", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "PUT /admin/routing": async (req) => {
        const body = (await req.json()) as Section;
        await gate;
        stored = { ...stored, ...body, router: body.router ?? stored.router };
        return json<ConfigPayload>(stored);
      },
    });
    const input = await screen.findByLabelText("Match model, rule 1");
    await user.type(input, "a");
    await user.click(save());
    await user.type(input, "b");
    release();

    await waitFor(() =>
      expect(screen.getByLabelText("Match model, rule 1")).toHaveValue(
        "claude-*ab",
      ),
    );
    await waitFor(() => expect(save()).toBeEnabled());
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });
});
