import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type Schemas = components["schemas"];
type User = Schemas["UserPayload"];
type Role = Schemas["RolePayload"];

const alice: User = {
  id: 2,
  username: "alice",
  is_active: true,
  created_at_ms: 1_700_000_000_000,
  roles: ["viewer"],
  permissions: [],
};

const roles: Role[] = [
  { id: 1, name: "admin", permissions: ["keys.manage", "users.manage"] },
  { id: 2, name: "viewer", permissions: ["usage.read"] },
];

function setup() {
  const user = userEvent.setup();
  let users: User[] = [alice];
  const updates: Schemas["UpdateUserRequest"][] = [];
  const deletedRoles: string[] = [];
  const view = renderApp("/ui/users", {
    "GET /admin/users": () => json<User[]>(users),
    "GET /admin/roles": () => json<Role[]>(roles),
    "GET /admin/permissions": () =>
      json<Schemas["PermissionCatalogue"]>({
        names: ["llm.invoke:*", "usage.read", "keys.manage", "users.manage"],
      }),
    "PUT /admin/users/2": async (req) => {
      const body = (await req.clone().json()) as Schemas["UpdateUserRequest"];
      updates.push(body);
      users = users.map((u) =>
        u.id === 2 ? { ...u, is_active: body.is_active ?? u.is_active } : u,
      );
      return json<User>(users[0]);
    },
    "DELETE /admin/roles/2": (req) => {
      deletedRoles.push(new URL(req.url).pathname);
      return new Response(null, { status: 204 });
    },
  });
  return { user, updates, deletedRoles, ...view };
}

describe("Users & Roles screen", () => {
  it("deactivates a user", async () => {
    const { user, updates } = setup();
    await user.click(
      await screen.findByRole("button", { name: "Deactivate alice" }),
    );
    await waitFor(() => expect(updates).toEqual([{ is_active: false }]));
    expect(
      await screen.findByRole("button", { name: "Activate alice" }),
    ).toBeInTheDocument();
  });

  it("offers no delete for the admin role", async () => {
    setup();
    expect(
      await screen.findByRole("button", { name: "Delete role viewer" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Delete role admin" }),
    ).toBeNull();
  });

  it("deletes a role after confirming", async () => {
    const { user, deletedRoles } = setup();
    await user.click(
      await screen.findByRole("button", { name: "Delete role viewer" }),
    );
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(deletedRoles).toEqual(["/admin/roles/2"]));
  });
});
