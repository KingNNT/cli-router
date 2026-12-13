import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption } from "@/test/select";
import { config } from "./providers/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Section = Schemas["ModelsSectionPayload"];

const withAlias: ConfigPayload = {
  ...config,
  models: [
    {
      name: "smart",
      strategy: "round_robin",
      targets: [
        { provider: "main-anthropic", model: "claude-sonnet-4" },
        { provider: "zai-coder", model: "glm-5" },
      ],
    },
  ],
};

function setup(
  current: ConfigPayload,
  put: (req: Request) => Response | Promise<Response> = () => json(current),
) {
  const user = userEvent.setup();
  const bodies: Section[] = [];
  const view = renderApp("/ui/models", {
    "GET /admin/config": () => json<ConfigPayload>(current),
    "PUT /admin/models": async (req) => {
      bodies.push((await req.clone().json()) as Section);
      return put(req);
    },
  });
  return { user, bodies, ...view };
}

const save = () => screen.getByRole("button", { name: "Save" });

describe("Models screen", () => {
  it("lists existing aliases and their targets", async () => {
    setup(withAlias);
    expect(await screen.findByLabelText("Alias name, model 1")).toHaveValue(
      "smart",
    );
    expect(screen.getByLabelText("Strategy, model 1")).toHaveTextContent(
      "Round robin",
    );
    expect(
      screen.getByLabelText("Provider, model 1 target 2"),
    ).toHaveTextContent("zai-coder");
    expect(
      screen.getByLabelText("Upstream model, model 1 target 2"),
    ).toHaveValue("glm-5");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("is reachable from the sidebar", async () => {
    setup(withAlias);
    expect(
      await screen.findByRole("link", { name: "Models" }),
    ).toBeInTheDocument();
  });

  it("adds an alias with two targets and saves the section", async () => {
    const { user, bodies } = setup({ ...config, models: [] });
    await screen.findByText(/No model aliases yet/);

    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.type(screen.getByLabelText("Alias name, model 1"), "fast");
    await chooseOption(
      user,
      screen.getByLabelText("Provider, model 1 target 1"),
      "zai-coder",
    );
    await user.type(
      screen.getByLabelText("Upstream model, model 1 target 1"),
      "glm-4.5-air",
    );
    await user.click(
      screen.getByRole("button", { name: "Add target, model 1" }),
    );
    await chooseOption(
      user,
      screen.getByLabelText("Provider, model 1 target 2"),
      "main-anthropic",
    );
    await user.type(
      screen.getByLabelText("Upstream model, model 1 target 2"),
      "claude-haiku-4",
    );
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(await screen.findByText("Models saved")).toBeInTheDocument();
    expect(bodies[0]).toEqual({
      models: [
        {
          name: "fast",
          strategy: "failover",
          targets: [
            { provider: "zai-coder", model: "glm-4.5-air" },
            { provider: "main-anthropic", model: "claude-haiku-4" },
          ],
        },
      ],
    });
  });

  it("removes a target and an alias", async () => {
    const { user, bodies } = setup({
      ...withAlias,
      models: [
        ...(withAlias.models ?? []),
        {
          name: "fast",
          targets: [{ provider: "zai-coder", model: "glm-4.5-air" }],
        },
      ],
    });
    await screen.findByLabelText("Alias name, model 1");
    await user.click(
      screen.getByRole("button", { name: "Remove target 1, model 1" }),
    );
    await user.click(screen.getByRole("button", { name: "Delete model 2" }));
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models).toEqual([
      {
        name: "smart",
        strategy: "round_robin",
        targets: [{ provider: "zai-coder", model: "glm-5" }],
      },
    ]);
  });

  it.each([
    ["", "Name is required"],
    ["my model", "Name must not contain spaces"],
  ])("rejects the alias name %j", async (name, message) => {
    const { user, bodies } = setup(withAlias);
    const input = await screen.findByLabelText("Alias name, model 1");
    await user.clear(input);
    if (name) await user.type(input, name);
    await user.click(save());
    expect(await screen.findByText(message)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a duplicate alias name", async () => {
    const { user, bodies } = setup(withAlias);
    await screen.findByLabelText("Alias name, model 1");
    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.type(screen.getByLabelText("Alias name, model 2"), "smart");
    await user.type(
      screen.getByLabelText("Upstream model, model 2 target 1"),
      "m",
    );
    await user.click(save());
    expect(await screen.findByText("Name is already used")).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects an alias without targets", async () => {
    const { user, bodies } = setup({
      ...config,
      models: [
        {
          name: "solo",
          targets: [{ provider: "zai-coder", model: "glm-5" }],
        },
      ],
    });
    await screen.findByLabelText("Alias name, model 1");
    await user.click(
      screen.getByRole("button", { name: "Remove target 1, model 1" }),
    );
    await user.click(save());
    expect(await screen.findByText("Add at least one target")).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a target without a model", async () => {
    const { user, bodies } = setup(withAlias);
    await user.clear(
      await screen.findByLabelText("Upstream model, model 1 target 2"),
    );
    await user.click(save());
    expect(
      await screen.findByText("Target 2: choose a provider and a model"),
    ).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("keeps the edits and shows the message when the server answers 400", async () => {
    const { user, bodies } = setup(withAlias, () =>
      json<Schemas["ErrorEnvelope"]>(
        {
          error: {
            type: "invalid_request",
            message: "model 'smart' references disabled provider 'zai-coder'",
          },
        },
        { status: 400 },
      ),
    );
    const input = await screen.findByLabelText("Alias name, model 1");
    await user.type(input, "2");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "references disabled provider",
    );
    expect(bodies).toHaveLength(1);
    expect(screen.getByLabelText("Alias name, model 1")).toHaveValue("smart2");
  });
});
