import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { adminMe, renderApp } from "@/test/renderApp";

type MeResponse = components["schemas"]["MeResponse"];

function renderAs(permissions: string[]) {
  renderApp("/ui/status", {
    "GET /auth/me": () =>
      json<MeResponse>({ id: 2, username: "viewer", permissions }),
    "GET /admin/status": () => json({}),
  });
}

describe("Sidebar", () => {
  it("hides Keys and Users & Roles without the permissions", async () => {
    renderAs(["usage.read"]);
    expect(await screen.findByText("viewer")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Keys" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Users & Roles" })).toBeNull();
  });

  it("shows Keys and Users & Roles with the permissions", async () => {
    renderAs(adminMe.permissions);
    expect(
      await screen.findByRole("link", { name: "Keys" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Users & Roles" }),
    ).toBeInTheDocument();
  });
});
