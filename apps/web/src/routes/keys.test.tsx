import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Schemas = components["schemas"];
type Key = Schemas["ApiKeyPayload"];

const SECRET = "sk-hub-abcd1234-very-secret-tail";

const existing: Key = {
  id: 3,
  name: "laptop",
  prefix: "ffff0000",
  created_at_ms: 1_700_000_000_000,
  roles: [],
  permissions: ["llm.invoke:*"],
};

function setup() {
  const user = userEvent.setup();
  let keys: Key[] = [existing];
  const created: Schemas["CreateApiKeyRequest"][] = [];
  const deleted: string[] = [];
  const view = renderApp("/ui/keys", {
    "GET /admin/keys": () => json<Key[]>(keys),
    "GET /admin/roles": () =>
      json<Schemas["RolePayload"][]>([
        { id: 1, name: "admin", permissions: [] },
      ]),
    "POST /admin/keys": async (req) => {
      const body = (await req.clone().json()) as Schemas["CreateApiKeyRequest"];
      created.push(body);
      const record: Key = {
        id: 7,
        name: body.name,
        prefix: "abcd1234",
        created_at_ms: 1_700_000_100_000,
        roles: body.roles ?? [],
        permissions: body.permissions ?? [],
      };
      keys = [...keys, record];
      return json<Schemas["CreateApiKeyResponse"]>(
        { key: SECRET, record },
        { status: 201 },
      );
    },
    "DELETE /admin/keys/3": (req) => {
      deleted.push(new URL(req.url).pathname);
      keys = keys.map((k) =>
        k.id === 3 ? { ...k, revoked_at_ms: 1_700_000_200_000 } : k,
      );
      return new Response(null, { status: 204 });
    },
  });
  return { user, created, deleted, ...view };
}

describe("Keys screen", () => {
  it("lists keys by prefix", async () => {
    setup();
    expect(await screen.findByText("laptop")).toBeInTheDocument();
    expect(screen.getByText(/ffff0000/)).toBeInTheDocument();
  });

  it("creates a key scoped to a model glob and shows the secret once", async () => {
    const { user, created } = setup();
    await user.click(await screen.findByRole("button", { name: "Create key" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Name"), "ci");
    await user.type(within(dialog).getByLabelText("Model glob"), "glm-*");
    await user.click(within(dialog).getByRole("button", { name: "Add model" }));
    await user.click(within(dialog).getByRole("button", { name: "Create" }));

    await waitFor(() => expect(created).toHaveLength(1));
    expect(created[0].name).toBe("ci");
    expect(created[0].permissions).toEqual(["llm.invoke:glm-*"]);

    const shown = await screen.findByRole("dialog", { name: "Key created" });
    expect(within(shown).getByText(SECRET)).toBeInTheDocument();
    expect(
      within(shown).getByText("This key is shown only once."),
    ).toBeInTheDocument();
    expect(
      within(shown).getByRole("button", { name: "Copy key" }),
    ).toBeInTheDocument();
    await user.click(within(shown).getByRole("button", { name: "Done" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(await screen.findByText(/abcd1234/)).toBeInTheDocument();
    expect(screen.queryByText(SECRET)).not.toBeInTheDocument();
  });

  it("revokes a key after confirming", async () => {
    const { user, deleted } = setup();
    await user.click(
      await screen.findByRole("button", { name: "Revoke laptop" }),
    );
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Revoke" }));
    await waitFor(() => expect(deleted).toEqual(["/admin/keys/3"]));
    expect(await screen.findByText("Revoked")).toBeInTheDocument();
  });
});
