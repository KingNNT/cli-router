import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption, optionTexts } from "@/test/select";
import { config, kinds } from "./accounts/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Section = Schemas["ModelsSectionPayload"];

const goCredential: Schemas["CredentialPayload"] = {
  name: "go-main",
  kind: "opencode_go",
  mode: "enabled",
  enabled: true,
  auth: { type: "bearer", value: "go-secret" },
};

const disabledCredential: Schemas["CredentialPayload"] = {
  name: "retired",
  kind: "zai",
  mode: "disabled",
  enabled: false,
  auth: { type: "api_key", value: "retired-key" },
};

const withModel: ConfigPayload = {
  ...config,
  credentials: [
    ...(config.credentials ?? []),
    goCredential,
    disabledCredential,
  ],
  models: [
    {
      name: "smart",
      strategy: "round_robin",
      targets: [
        {
          credential: "main-anthropic",
          model: "claude-sonnet-4",
          thinking_level: "high",
          thinking_force: true,
        },
        { credential: "zai-coder", model: "glm-5", format: "openai" },
      ],
    },
  ],
};

function setup(
  current: ConfigPayload,
  put: (req: Request) => Response | Promise<Response> = () => json(current),
  kindsResponse: () => Response | Promise<Response> = () =>
    json<Schemas["CredentialKindsResponse"]>(kinds),
) {
  const user = userEvent.setup();
  const bodies: Section[] = [];
  const view = renderApp("/ui/models", {
    "GET /admin/config": () => json<ConfigPayload>(current),
    "GET /admin/credential-kinds": kindsResponse,
    "PUT /admin/models": async (req) => {
      bodies.push((await req.clone().json()) as Section);
      return put(req);
    },
  });
  return { user, bodies, ...view };
}

const save = () => screen.getByRole("button", { name: "Save" });

describe("Models screen", () => {
  it("lists existing models with per-target thinking and format", async () => {
    setup(withModel);
    expect(await screen.findByLabelText("Name, model 1")).toHaveValue("smart");
    expect(screen.getByLabelText("Strategy, model 1")).toHaveTextContent(
      "Round robin",
    );
    expect(
      screen.getByLabelText("Credential, model 1 target 1"),
    ).toHaveTextContent("main-anthropic");
    expect(
      screen.getByLabelText("Thinking level, model 1 target 1"),
    ).toHaveTextContent("high");
    expect(
      screen.getByLabelText("Force thinking level, model 1 target 1"),
    ).toBeChecked();
    expect(
      screen.getByLabelText("Credential, model 1 target 2"),
    ).toHaveTextContent("zai-coder");
    expect(
      screen.getByLabelText("Upstream model, model 1 target 2"),
    ).toHaveValue("glm-5");
    expect(screen.getByLabelText("Format, model 1 target 2")).toHaveTextContent(
      "OpenAI chat",
    );
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("treats a stored thinking_level of 'unset' as unchanged and sends null for it", async () => {
    const { user, bodies } = setup({
      ...withModel,
      models: [
        {
          name: "plain",
          targets: [
            {
              credential: "zai-coder",
              model: "glm-5",
              thinking_level: "unset",
              thinking_force: false,
            },
          ],
        },
      ],
    });
    const name = await screen.findByLabelText("Name, model 1");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();

    await user.type(name, "2");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models[0]).toMatchObject({
      name: "plain2",
      targets: [{ credential: "zai-coder", thinking_level: null }],
    });
  });

  it("keeps Save disabled until the credential kinds have loaded", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const { user, bodies } = setup(withModel, undefined, async () => {
      await gate;
      return json<Schemas["CredentialKindsResponse"]>(kinds);
    });
    await user.type(await screen.findByLabelText("Name, model 1"), "2");
    expect(save()).toBeDisabled();
    expect(bodies).toHaveLength(0);

    release();
    await waitFor(() => expect(save()).toBeEnabled());
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(
      screen.queryByText(/thinking level .* is not offered/),
    ).not.toBeInTheDocument();
  });

  it("is reachable from the sidebar", async () => {
    setup(withModel);
    expect(
      await screen.findByRole("link", { name: "Models" }),
    ).toBeInTheDocument();
  });

  it("adds a model with two targets and saves thinking and format to PUT /admin/models", async () => {
    const { user, bodies } = setup({ ...withModel, models: [] });
    await screen.findByText(/No models yet/);

    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.type(screen.getByLabelText("Name, model 1"), "fast");
    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 1"),
      "zai-coder",
    );
    await user.type(
      screen.getByLabelText("Upstream model, model 1 target 1"),
      "glm-4.5-air",
    );
    await chooseOption(
      user,
      screen.getByLabelText("Format, model 1 target 1"),
      "Format: OpenAI chat",
    );
    await user.click(
      screen.getByRole("button", { name: "Add target, model 1" }),
    );
    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 2"),
      "main-anthropic",
    );
    await user.type(
      screen.getByLabelText("Upstream model, model 1 target 2"),
      "claude-haiku-4",
    );
    await chooseOption(
      user,
      screen.getByLabelText("Thinking level, model 1 target 2"),
      "Thinking: high",
    );
    await user.click(
      screen.getByLabelText("Force thinking level, model 1 target 2"),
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
            {
              credential: "zai-coder",
              model: "glm-4.5-air",
              thinking_level: null,
              thinking_force: false,
              format: "openai",
            },
            {
              credential: "main-anthropic",
              model: "claude-haiku-4",
              thinking_level: "high",
              thinking_force: true,
              format: null,
            },
          ],
        },
      ],
    });
  });

  it("offers only the thinking levels of the credential's kind and hides the select when it has none", async () => {
    const { user } = setup({ ...withModel, models: [] });
    await screen.findByText(/No models yet/);
    await user.click(screen.getByRole("button", { name: "Add model" }));

    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 1"),
      "main-anthropic",
    );
    expect(
      await optionTexts(
        user,
        screen.getByLabelText("Thinking level, model 1 target 1"),
      ),
    ).toEqual([
      "Thinking: unset",
      "Thinking: off",
      "Thinking: low",
      "Thinking: medium",
      "Thinking: high",
      "Thinking: xhigh",
      "Thinking: max",
    ]);

    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 1"),
      "go-main",
    );
    expect(
      screen.queryByLabelText("Thinking level, model 1 target 1"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByLabelText("Force thinking level, model 1 target 1"),
    ).not.toBeInTheDocument();
  });

  it("shows the force checkbox only once a level is chosen, and resets a level the new kind lacks", async () => {
    const { user, bodies } = setup(withModel);
    await screen.findByLabelText("Name, model 1");
    // Target 2 (z.ai) has no level yet: no force checkbox.
    expect(
      screen.queryByLabelText("Force thinking level, model 1 target 2"),
    ).not.toBeInTheDocument();

    // Moving target 1 (level high, forced) to a kind without levels drops both.
    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 1"),
      "go-main",
    );
    expect(
      screen.queryByLabelText("Thinking level, model 1 target 1"),
    ).not.toBeInTheDocument();
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models[0].targets[0]).toMatchObject({
      credential: "go-main",
      thinking_level: null,
      thinking_force: false,
    });
  });

  it("offers existing credentials but not disabled ones", async () => {
    const { user } = setup({ ...withModel, models: [] });
    await screen.findByText(/No models yet/);
    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.click(screen.getByLabelText("Credential, model 1 target 1"));
    expect(await screen.findByText("go-main")).toBeInTheDocument();
    expect(screen.getByText("zai-coder")).toBeInTheDocument();
    expect(screen.queryByText("retired")).not.toBeInTheDocument();
  });

  it("adds a model from the template of a credential kind", async () => {
    const { user, bodies } = setup({ ...withModel, models: [] });
    await screen.findByText(/No models yet/);

    await user.click(screen.getByRole("button", { name: "Add from template" }));
    const dialog = within(await screen.findByRole("dialog"));
    // Only opencode_go suggests models in the fixture.
    expect(dialog.getByRole("button", { name: /gpt-\*/ })).toBeInTheDocument();
    expect(dialog.queryByText(/main-anthropic/)).not.toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: /minimax-\*/ }));

    expect(await screen.findByLabelText("Name, model 1")).toHaveValue(
      "minimax-*",
    );
    expect(
      screen.getByLabelText("Credential, model 1 target 1"),
    ).toHaveTextContent("go-main");
    expect(
      screen.getByLabelText("Upstream model, model 1 target 1"),
    ).toHaveValue("*");
    expect(screen.getByLabelText("Format, model 1 target 1")).toHaveTextContent(
      "Anthropic",
    );

    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models).toEqual([
      {
        name: "minimax-*",
        strategy: "failover",
        targets: [
          {
            credential: "go-main",
            model: "*",
            thinking_level: null,
            thinking_force: false,
            format: "anthropic",
          },
        ],
      },
    ]);
  });

  it("does not offer a template whose model name is already in the list", async () => {
    const { user } = setup({
      ...withModel,
      models: [
        {
          name: "minimax-*",
          targets: [{ credential: "go-main", model: "*" }],
        },
      ],
    });
    await screen.findByLabelText("Name, model 1");
    await user.click(screen.getByRole("button", { name: "Add from template" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(
      dialog.queryByRole("button", { name: /minimax-\*/ }),
    ).not.toBeInTheDocument();
    expect(dialog.getByRole("button", { name: /gpt-\*/ })).toBeInTheDocument();
  });

  it("accepts a wildcard name with a pass-through target", async () => {
    const { user, bodies } = setup({ ...withModel, models: [] });
    await screen.findByText(/No models yet/);
    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.type(screen.getByLabelText("Name, model 1"), "claude-*");
    await chooseOption(
      user,
      screen.getByLabelText("Credential, model 1 target 1"),
      "main-anthropic",
    );
    await user.type(
      screen.getByLabelText("Upstream model, model 1 target 1"),
      "*",
    );
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models[0]).toMatchObject({
      name: "claude-*",
      targets: [{ credential: "main-anthropic", model: "*" }],
    });
  });

  it("removes a target and a model", async () => {
    const { user, bodies } = setup({
      ...withModel,
      models: [
        ...(withModel.models ?? []),
        {
          name: "fast",
          targets: [{ credential: "zai-coder", model: "glm-4.5-air" }],
        },
      ],
    });
    await screen.findByLabelText("Name, model 1");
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
        targets: [
          {
            credential: "zai-coder",
            model: "glm-5",
            thinking_level: null,
            thinking_force: false,
            format: "openai",
          },
        ],
      },
    ]);
  });

  it("reorders targets", async () => {
    const { user, bodies } = setup(withModel);
    await screen.findByLabelText("Name, model 1");
    await user.click(
      screen.getByRole("button", { name: "Move target 2 up, model 1" }),
    );
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].models[0].targets.map((t) => t.credential)).toEqual([
      "zai-coder",
      "main-anthropic",
    ]);
  });

  it.each([
    ["", "Name is required"],
    ["my model", "Name must not contain spaces"],
  ])("rejects the model name %j", async (name, message) => {
    const { user, bodies } = setup(withModel);
    const input = await screen.findByLabelText("Name, model 1");
    await user.clear(input);
    if (name) await user.type(input, name);
    await user.click(save());
    expect(await screen.findByText(message)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("blocks a duplicate model name with a message", async () => {
    const { user, bodies } = setup(withModel);
    await screen.findByLabelText("Name, model 1");
    await user.click(screen.getByRole("button", { name: "Add model" }));
    await user.type(screen.getByLabelText("Name, model 2"), "smart");
    await user.type(
      screen.getByLabelText("Upstream model, model 2 target 1"),
      "m",
    );
    await user.click(save());
    expect(await screen.findByText("Name is already used")).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a model without targets", async () => {
    const { user, bodies } = setup({
      ...withModel,
      models: [
        {
          name: "solo",
          targets: [{ credential: "zai-coder", model: "glm-5" }],
        },
      ],
    });
    await screen.findByLabelText("Name, model 1");
    await user.click(
      screen.getByRole("button", { name: "Remove target 1, model 1" }),
    );
    await user.click(save());
    expect(await screen.findByText("Add at least one target")).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a target without an upstream model", async () => {
    const { user, bodies } = setup(withModel);
    await user.clear(
      await screen.findByLabelText("Upstream model, model 1 target 2"),
    );
    await user.click(save());
    expect(
      await screen.findByText(/Target 2: enter an upstream model/),
    ).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a target naming a credential that no longer exists", async () => {
    const { user, bodies } = setup({
      ...withModel,
      models: [
        {
          name: "orphan",
          targets: [{ credential: "gone", model: "m" }],
        },
      ],
    });
    await screen.findByLabelText("Name, model 1");
    await user.type(screen.getByLabelText("Name, model 1"), "2");
    await user.click(save());
    expect(
      await screen.findByText("Target 1: credential 'gone' does not exist"),
    ).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("rejects a target naming a disabled credential", async () => {
    const { user, bodies } = setup({
      ...withModel,
      models: [
        {
          name: "parked",
          targets: [{ credential: "retired", model: "m" }],
        },
      ],
    });
    await screen.findByLabelText("Name, model 1");
    await user.type(screen.getByLabelText("Name, model 1"), "2");
    await user.click(save());
    expect(
      await screen.findByText("Target 1: credential 'retired' is disabled"),
    ).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("keeps the edits and shows the message when the server answers 400", async () => {
    const { user, bodies } = setup(withModel, () =>
      json<Schemas["ErrorEnvelope"]>(
        {
          error: {
            type: "invalid_request",
            message: "model 'smart' references disabled credential 'zai-coder'",
          },
        },
        { status: 400 },
      ),
    );
    const input = await screen.findByLabelText("Name, model 1");
    await user.type(input, "2");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "references disabled credential",
    );
    expect(bodies).toHaveLength(1);
    expect(screen.getByLabelText("Name, model 1")).toHaveValue("smart2");
  });
});
