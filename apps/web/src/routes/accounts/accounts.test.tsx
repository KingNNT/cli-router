import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { type FakeRoutes, json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption, optionTexts } from "@/test/select";
import {
  ANTHROPIC_STORED_VALUE,
  anthropicCredential,
  config,
  kinds,
  ZAI_STORED_VALUE,
} from "./fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];

const baseRoutes: FakeRoutes = {
  "GET /admin/config": () => json<ConfigPayload>(config),
  "GET /admin/credential-kinds": () =>
    json<Schemas["CredentialKindsResponse"]>(kinds),
};

function renderAccounts(extra: FakeRoutes = {}) {
  const user = userEvent.setup();
  const view = renderApp("/ui/credentials", { ...baseRoutes, ...extra });
  return { user, ...view };
}

async function rowFor(name: string) {
  const cell = await screen.findByRole("cell", { name });
  const row = cell.closest("tr");
  if (!row) throw new Error(`no row for ${name}`);
  return within(row);
}

/** Records request bodies so tests can assert on what was sent. */
function capture<T>(response: () => Response) {
  const bodies: T[] = [];
  const handler = async (req: Request) => {
    bodies.push((await req.json()) as T);
    return response();
  };
  return { bodies, handler };
}

describe("Credentials screen", () => {
  it("lists credentials with kind and mode and masks secrets until revealed", async () => {
    const { user } = renderAccounts();

    const anthropic = await rowFor("main-anthropic");
    expect(anthropic.getByText("Anthropic")).toBeInTheDocument();
    expect(
      anthropic.getByLabelText("Mode for main-anthropic"),
    ).toHaveTextContent("Enabled");
    const zai = await rowFor("zai-coder");
    expect(zai.getByText("Z.ai")).toBeInTheDocument();
    expect(zai.getByLabelText("Mode for zai-coder")).toHaveTextContent(
      "Monitor",
    );

    expect(document.body.innerHTML).not.toContain(ANTHROPIC_STORED_VALUE);
    expect(document.body.innerHTML).not.toContain(ZAI_STORED_VALUE);

    await user.click(
      anthropic.getByRole("button", {
        name: "Reveal secret for main-anthropic",
      }),
    );
    expect(anthropic.getByText(ANTHROPIC_STORED_VALUE)).toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(ZAI_STORED_VALUE);
  });

  it("does not put the stored secret in the edit form", async () => {
    const { user } = renderAccounts();
    const row = await rowFor("main-anthropic");
    await user.click(row.getByRole("button", { name: "Edit main-anthropic" }));

    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByLabelText("Name")).toHaveValue("main-anthropic");
    expect(within(dialog).getByLabelText("Name")).toHaveAttribute("readonly");
    expect(document.body.innerHTML).not.toContain(ANTHROPIC_STORED_VALUE);
  });

  it("edit without touching secret sends keep_stored_auth true", async () => {
    const put = capture<Schemas["CredentialUpdateRequest"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "PUT /admin/credentials/main-anthropic": put.handler,
    });
    const row = await rowFor("main-anthropic");
    await user.click(row.getByRole("button", { name: "Edit main-anthropic" }));
    const dialog = within(await screen.findByRole("dialog"));

    await user.type(
      dialog.getByLabelText("Anthropic base URL"),
      "https://proxy.example",
    );
    await user.click(dialog.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(put.bodies).toHaveLength(1));
    const body = put.bodies[0];
    expect(body.keep_stored_auth).toBe(true);
    expect(body.credential.name).toBe("main-anthropic");
    expect(body.credential.anthropic_base_url).toBe("https://proxy.example");
    expect(body.credential).not.toHaveProperty("thinking_level");
    expect(body.credential).not.toHaveProperty("model_formats");
    expect(body.credential.auth).toEqual({ type: "api_key", value: "" });
    expect(JSON.stringify(body)).not.toContain(ANTHROPIC_STORED_VALUE);
    expect(body.credential.max_concurrent).toBe(4);
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });

  it("typing a new secret sends keep_stored_auth false with the new value", async () => {
    const put = capture<Schemas["CredentialUpdateRequest"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "PUT /admin/credentials/main-anthropic": put.handler,
    });
    const row = await rowFor("main-anthropic");
    await user.click(row.getByRole("button", { name: "Edit main-anthropic" }));
    const dialog = within(await screen.findByRole("dialog"));

    await user.type(dialog.getByLabelText("API key"), "sk-new-key");
    await user.click(dialog.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(put.bodies).toHaveLength(1));
    expect(put.bodies[0].keep_stored_auth).toBe(false);
    expect(put.bodies[0].credential.auth).toEqual({
      type: "api_key",
      value: "sk-new-key",
    });
  });

  it("switching kind to codex shows only that kind's auth types", async () => {
    const { user } = renderAccounts();
    await user.click(
      await screen.findByRole("button", { name: "Add credential" }),
    );
    const dialog = within(await screen.findByRole("dialog"));

    await chooseOption(user, dialog.getByLabelText("Kind"), "Codex");

    expect(await optionTexts(user, dialog.getByLabelText("Auth type"))).toEqual(
      [
        "Passthrough (client's own credentials)",
        "API key (x-api-key)",
        "Bearer token",
        "OpenAI OAuth",
        "Codex CLI login (~/.codex/auth.json)",
      ],
    );
    expect(dialog.queryByLabelText("Format mode")).not.toBeInTheDocument();
    expect(dialog.getByLabelText("OpenAI base URL")).toHaveValue(
      "https://chatgpt.com/backend-api/codex",
    );
  });

  it("shows kind-specific fields and no thinking or model-format fields", async () => {
    const { user } = renderAccounts();
    await user.click(
      await screen.findByRole("button", { name: "Add credential" }),
    );
    const dialog = within(await screen.findByRole("dialog"));

    await chooseOption(user, dialog.getByLabelText("Kind"), "MiniMax");
    expect(dialog.getByLabelText("Thinking mode")).toBeInTheDocument();
    expect(dialog.queryByLabelText("Thinking level")).not.toBeInTheDocument();

    await chooseOption(user, dialog.getByLabelText("Kind"), "OpenCode Go");
    expect(dialog.queryByLabelText("Thinking mode")).not.toBeInTheDocument();
    expect(dialog.queryByLabelText("Model formats")).not.toBeInTheDocument();
    expect(dialog.getByLabelText("Anthropic base URL")).toHaveValue(
      "https://opencode.ai/zen/go",
    );
  });

  it("creates a credential with POST after client-side validation", async () => {
    const post = capture<Schemas["CredentialPayload"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "POST /admin/credentials": post.handler,
    });
    await user.click(
      await screen.findByRole("button", { name: "Add credential" }),
    );
    const dialog = within(await screen.findByRole("dialog"));

    await user.type(dialog.getByLabelText("Name"), "bad name");
    await chooseOption(user, dialog.getByLabelText("Kind"), "Z.ai");
    await chooseOption(
      user,
      dialog.getByLabelText("Auth type"),
      "API key (x-api-key)",
    );
    await user.click(dialog.getByRole("button", { name: "Save" }));

    expect(
      dialog.getByText("name may contain only letters, digits, '-' and '_'"),
    ).toBeInTheDocument();
    expect(
      dialog.getByText("auth value is required for api_key and bearer"),
    ).toBeInTheDocument();
    expect(post.bodies).toHaveLength(0);

    await user.clear(dialog.getByLabelText("Name"));
    await user.type(dialog.getByLabelText("Name"), "zai-two");
    await user.type(dialog.getByLabelText("API key"), "zk-1");
    await user.click(dialog.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(post.bodies).toHaveLength(1));
    expect(post.bodies[0]).toMatchObject({
      name: "zai-two",
      kind: "zai",
      mode: "enabled",
      enabled: true,
      auth: { type: "api_key", value: "zk-1" },
      anthropic_base_url: "https://api.z.ai/api/anthropic",
      openai_base_url: "https://api.z.ai/api/paas/v4",
    });
  });

  it("server 400 keeps edits and shows message", async () => {
    const { user } = renderAccounts({
      "PUT /admin/credentials/main-anthropic": () =>
        json<Schemas["ApiError"]>({ error: "bad url" }, { status: 400 }),
    });
    const row = await rowFor("main-anthropic");
    await user.click(row.getByRole("button", { name: "Edit main-anthropic" }));
    const dialog = within(await screen.findByRole("dialog"));

    await user.type(dialog.getByLabelText("Anthropic base URL"), "nope");
    await user.click(dialog.getByRole("button", { name: "Save" }));

    expect(await dialog.findByRole("alert")).toHaveTextContent("bad url");
    expect(dialog.getByLabelText("Anthropic base URL")).toHaveValue("nope");
  });

  it("delete requires confirmation", async () => {
    let deletes = 0;
    const { user } = renderAccounts({
      "DELETE /admin/credentials/zai-coder": () => {
        deletes += 1;
        return json<ConfigPayload>({
          ...config,
          credentials: [anthropicCredential],
        });
      },
    });
    const row = await rowFor("zai-coder");
    await user.click(row.getByRole("button", { name: "Delete zai-coder" }));

    const confirm = within(await screen.findByRole("alertdialog"));
    expect(
      confirm.getByText("Delete credential zai-coder?"),
    ).toBeInTheDocument();
    expect(deletes).toBe(0);
    await user.click(confirm.getByRole("button", { name: "Cancel" }));
    expect(deletes).toBe(0);

    await user.click(row.getByRole("button", { name: "Delete zai-coder" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", {
        name: "Delete",
      }),
    );
    await waitFor(() => expect(deletes).toBe(1));
  });

  it("shows the server message when a delete is rejected", async () => {
    const { user } = renderAccounts({
      "DELETE /admin/credentials/main-anthropic": () =>
        json<Schemas["ErrorEnvelope"]>(
          {
            error: {
              type: "conflict",
              message:
                "credential 'main-anthropic' is used by model 'claude-*' target #1, quota rule #1",
            },
          },
          { status: 409 },
        ),
    });
    const row = await rowFor("main-anthropic");
    await user.click(
      row.getByRole("button", { name: "Delete main-anthropic" }),
    );
    const confirm = within(await screen.findByRole("alertdialog"));
    await user.click(confirm.getByRole("button", { name: "Delete" }));

    const alert = await confirm.findByRole("alert");
    expect(alert).toHaveTextContent("Couldn't delete");
    expect(alert).toHaveTextContent(
      "used by model 'claude-*' target #1, quota rule #1",
    );
  });

  it("mode toggle sends PUT with mode", async () => {
    const put = capture<Schemas["CredentialUpdateRequest"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "PUT /admin/credentials/main-anthropic": put.handler,
    });
    const row = await rowFor("main-anthropic");

    await chooseOption(
      user,
      row.getByLabelText("Mode for main-anthropic"),
      "Disabled",
    );

    await waitFor(() => expect(put.bodies).toHaveLength(1));
    expect(put.bodies[0].keep_stored_auth).toBe(true);
    expect(put.bodies[0].credential).toMatchObject({
      name: "main-anthropic",
      mode: "disabled",
      enabled: false,
    });
    expect(put.bodies[0].credential.auth).toEqual({
      type: "api_key",
      value: "",
    });
    expect(JSON.stringify(put.bodies[0])).not.toContain(ANTHROPIC_STORED_VALUE);
  });

  it("mode toggle keeps edits made since the page loaded", async () => {
    let reads = 0;
    const put = capture<Schemas["CredentialUpdateRequest"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "GET /admin/config": () => {
        reads += 1;
        if (reads === 1) return json<ConfigPayload>(config);
        // Another client changed the base URL after this page loaded.
        return json<ConfigPayload>({
          ...config,
          credentials: (config.credentials ?? []).map((c) =>
            c.name === "main-anthropic"
              ? { ...c, anthropic_base_url: "https://edited.example" }
              : c,
          ),
        });
      },
      "PUT /admin/credentials/main-anthropic": put.handler,
    });
    const row = await rowFor("main-anthropic");

    await chooseOption(
      user,
      row.getByLabelText("Mode for main-anthropic"),
      "Disabled",
    );

    await waitFor(() => expect(put.bodies).toHaveLength(1));
    expect(put.bodies[0].credential).toMatchObject({
      mode: "disabled",
      anthropic_base_url: "https://edited.example",
    });
  });

  it("test dialog prefills the suggested model and shows the result", async () => {
    const post = capture<Schemas["TestProviderRequest"]>(() =>
      json<Schemas["TestProviderResponse"]>({
        success: false,
        latency_ms: 812,
        status_code: 401,
        error: '{"type":"error","error":{"message":"invalid x-api-key"}}',
      }),
    );
    const { user } = renderAccounts({
      "POST /admin/credentials/main-anthropic/test": post.handler,
    });
    const row = await rowFor("main-anthropic");
    await user.click(row.getByRole("button", { name: "Test main-anthropic" }));
    const dialog = within(await screen.findByRole("dialog"));

    expect(dialog.getByLabelText("Model")).toHaveValue(
      "claude-3-5-haiku-latest",
    );
    await user.click(dialog.getByRole("button", { name: "Run test" }));

    expect(await dialog.findByText("812 ms")).toBeInTheDocument();
    expect(dialog.getByText("HTTP 401")).toBeInTheDocument();
    expect(dialog.getByText(/invalid x-api-key/)).toBeInTheDocument();
    expect(post.bodies[0]).toEqual({ model: "claude-3-5-haiku-latest" });
    expect(row.getByText("Failed · 812 ms")).toBeInTheDocument();
  });

  it("kind change while editing requires a new secret and sends keep_stored_auth false", async () => {
    const put = capture<Schemas["CredentialUpdateRequest"]>(() =>
      json<ConfigPayload>(config),
    );
    const { user } = renderAccounts({
      "PUT /admin/credentials/zai-coder": put.handler,
    });
    const row = await rowFor("zai-coder");
    await user.click(row.getByRole("button", { name: "Edit zai-coder" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(
      dialog.getByText(/Leave blank to keep the stored value/),
    ).toBeInTheDocument();

    await chooseOption(user, dialog.getByLabelText("Kind"), "MiniMax");
    expect(dialog.getByLabelText("Auth type")).toHaveTextContent(
      "Bearer token",
    );
    expect(
      dialog.queryByText(/Leave blank to keep the stored value/),
    ).not.toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "Save" }));

    expect(
      dialog.getByText("auth value is required for api_key and bearer"),
    ).toBeInTheDocument();
    expect(put.bodies).toHaveLength(0);

    await user.type(dialog.getByLabelText("Token"), "mm-token");
    await user.click(dialog.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(put.bodies).toHaveLength(1));
    expect(put.bodies[0].keep_stored_auth).toBe(false);
    expect(put.bodies[0].credential).toMatchObject({
      kind: "minimax",
      auth: { type: "bearer", value: "mm-token" },
    });
  });

  it("flags a stored kind this proxy doesn't know and blocks saving", async () => {
    const legacy: Schemas["CredentialPayload"] = {
      name: "old-one",
      kind: "retired_kind",
      mode: "enabled",
      auth: { type: "passthrough" },
    };
    const { user } = renderAccounts({
      "GET /admin/config": () =>
        json<ConfigPayload>({ ...config, credentials: [legacy] }),
    });
    const row = await rowFor("old-one");
    await user.click(row.getByRole("button", { name: "Edit old-one" }));
    const dialog = within(await screen.findByRole("dialog"));

    expect(dialog.getByRole("alert")).toHaveTextContent(
      "Kind 'retired_kind' is unknown to this proxy",
    );
    expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  });
});
