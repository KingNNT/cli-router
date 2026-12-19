import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { config } from "@/routes/accounts/fixtures";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type ConfigPayload = components["schemas"]["ConfigPayload"];

describe("App shell", () => {
  it("groups navigation into Overview and Configure", async () => {
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(config),
      "GET /admin/status": () => json({}),
    });
    const nav = await screen.findByRole("navigation", { name: "Main" });
    const overview = within(nav).getByRole("group", { name: "Overview" });
    const configure = within(nav).getByRole("group", { name: "Configure" });
    const links = (el: HTMLElement) =>
      within(el)
        .getAllByRole("link")
        .map((a) => a.textContent);
    expect(links(overview)).toEqual([
      "Status",
      "Usage",
      "Local usage",
      "Requests",
      "Account",
    ]);
    expect(links(configure)).toEqual([
      "Credentials",
      "Models",
      "Quota",
      "Settings",
    ]);
    expect(within(nav).getByRole("link", { name: "Settings" })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("is branded llm-hub", async () => {
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(config),
      "GET /admin/status": () => json({}),
    });
    expect(
      await screen.findByRole("link", { name: "llm-hub home" }),
    ).toBeInTheDocument();
    expect(document.body.textContent).not.toContain("cli-router");
  });

  it("collapses and expands the sidebar from the edge arrow", async () => {
    const user = userEvent.setup();
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(config),
      "GET /admin/status": () => json({}),
    });
    const collapse = await screen.findByRole("button", {
      name: "Collapse sidebar",
    });
    expect(collapse).toHaveAttribute("aria-expanded", "true");
    await user.click(collapse);
    const expand = screen.getByRole("button", { name: "Expand sidebar" });
    expect(expand).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelector('[data-slot="sidebar"]')).toHaveAttribute(
      "data-collapsible",
      "icon",
    );
    await user.click(expand);
    expect(
      screen.getByRole("button", { name: "Collapse sidebar" }),
    ).toBeInTheDocument();
  });

  it("has no Routing link", async () => {
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(config),
      "GET /admin/status": () => json({}),
    });
    await screen.findByLabelText("Port");
    expect(screen.queryByRole("link", { name: "Routing" })).toBeNull();
  });

  it("shows the save bar only when a section has unsaved changes", async () => {
    const user = userEvent.setup();
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(config),
      "GET /admin/status": () => json({}),
    });
    const port = await screen.findByLabelText("Port");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    await user.type(port, "1");
    expect(
      screen.getByRole("region", { name: "Unsaved changes" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  });
});
