import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { config } from "./providers/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Settings = Schemas["SettingsPayload"];

const current: ConfigPayload = {
  ...config,
  proxy_db: "/data/proxy.db",
  pricing_db: null,
};

function setup(respond?: (body: Settings) => Response, managed = false) {
  const user = userEvent.setup();
  const bodies: Settings[] = [];
  const view = renderApp("/ui/settings", {
    "GET /admin/config": () => json<ConfigPayload>(current),
    "GET /admin/status": () => json({ managed_by_container: managed }),
    "PUT /admin/settings": async (req) => {
      const body = (await req.clone().json()) as Settings;
      bodies.push(body);
      return respond?.(body) ?? json<ConfigPayload>({ ...current, ...body });
    },
  });
  return { user, bodies, ...view };
}

const save = () => screen.getByRole("button", { name: "Save" });

describe("Settings screen", () => {
  it("shows the current settings", async () => {
    setup();
    expect(await screen.findByLabelText("Port")).toHaveValue(8787);
    expect(screen.getByLabelText("Proxy database path")).toHaveValue(
      "/data/proxy.db",
    );
    expect(screen.getByLabelText("Pricing database path")).toHaveValue("");
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
  });

  it("shows port and database paths read-only when the proxy runs in a container", async () => {
    const { bodies } = setup(undefined, true);

    expect(
      await screen.findByText(/managed by the Docker setup/),
    ).toBeInTheDocument();

    expect(screen.getByLabelText("Port")).toBeDisabled();
    expect(screen.getByLabelText("Proxy database path")).toBeDisabled();
    expect(screen.getByLabelText("Pricing database path")).toBeDisabled();

    // Nothing is editable, so Save is disabled and no request (no port
    // change) can be sent.
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    expect(bodies).toHaveLength(0);
  });

  it("keeps fields editable outside a container", async () => {
    setup();

    expect(await screen.findByLabelText("Port")).toBeEnabled();
    expect(screen.getByLabelText("Proxy database path")).toBeEnabled();
    expect(screen.getByLabelText("Pricing database path")).toBeEnabled();
    expect(
      screen.queryByText(/managed by the Docker setup/),
    ).not.toBeInTheDocument();
  });

  it("does not save an edit made before the status resolved to container-managed", async () => {
    let managed = false;
    const user = userEvent.setup();
    const bodies: Settings[] = [];
    const view = renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(current),
      "GET /admin/status": () => json({ managed_by_container: managed }),
      "PUT /admin/settings": async (req) => {
        const body = (await req.clone().json()) as Settings;
        bodies.push(body);
        return json<ConfigPayload>({ ...current, ...body });
      },
    });

    // Edit while the screen is not yet known to be container-managed.
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "9000");

    // The status then resolves to container-managed; the fields become
    // read-only but the draft is still dirty, so Save stays enabled.
    managed = true;
    await view.queryClient.refetchQueries({ queryKey: ["status"] });
    expect(
      await screen.findByText(/managed by the Docker setup/),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Port")).toBeDisabled();

    await user.click(save());

    expect(bodies).toHaveLength(0);
  });

  it("shows a restart notice after saving a changed port", async () => {
    const { user, bodies } = setup();
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "9000");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({ port: 9000, proxy_db: "/data/proxy.db" });
    expect(await screen.findByText(/Restart required/)).toBeVisible();
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
  });

  it("shows a restart notice after saving a changed pricing path", async () => {
    const { user, bodies } = setup();
    const path = await screen.findByLabelText("Pricing database path");
    await user.type(path, "/data/pricing.db");
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].pricing_db).toBe("/data/pricing.db");
    expect(await screen.findByText(/Restart required/)).toBeVisible();
    expect(
      screen.getByText(/new pricing database path takes effect/),
    ).toBeVisible();
    expect(screen.queryByText(/listen on/)).not.toBeInTheDocument();
  });

  it("shows a restart notice after saving a changed proxy path", async () => {
    const { user, bodies } = setup();
    const path = await screen.findByLabelText("Proxy database path");
    await user.clear(path);
    await user.type(path, "/data/other.db");
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].proxy_db).toBe("/data/other.db");
    expect(await screen.findByText(/Restart required/)).toBeVisible();
    expect(
      screen.getByText(/new proxy database path takes effect/),
    ).toBeVisible();
  });

  it("shows no restart notice when a save changes nothing that needs one", async () => {
    const { user, bodies } = setup();
    const path = await screen.findByLabelText("Proxy database path");
    await user.type(path, " ");
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    await waitFor(() =>
      expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument(),
    );
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
  });

  it("rejects an out-of-range port before sending", async () => {
    const { user, bodies } = setup();
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "70000");
    await user.click(save());
    expect(await screen.findByText(/Port must be/)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("keeps the edits and shows the message on a 400", async () => {
    const { user } = setup(() =>
      json<Schemas["ErrorEnvelope"]>(
        { error: { type: "invalid_request", message: "port in use" } },
        { status: 400 },
      ),
    );
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "9000");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("port in use");
    expect(screen.getByLabelText("Port")).toHaveValue(9000);
  });

  it("asks before navigating away with unsaved changes", async () => {
    const { user, router } = setup();
    const port = await screen.findByLabelText("Port");
    await user.type(port, "1");
    await user.click(screen.getByRole("link", { name: "Routing" }));
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/settings");
  });

  it("does not block navigation after a successful save", async () => {
    let stored = current;
    const user = userEvent.setup();
    const view = renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "PUT /admin/settings": async (req) => {
        const body = (await req.json()) as Settings;
        stored = { ...stored, ...body };
        return json<ConfigPayload>(stored);
      },
      "GET /admin/status": () => json({}),
    });
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "9000");
    await user.click(save());
    await screen.findByText(/Restart required/);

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
    let stored = current;
    const user = userEvent.setup();
    renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "GET /admin/status": () => json({}),
      "PUT /admin/settings": async (req) => {
        const body = (await req.json()) as Settings;
        await gate;
        stored = { ...stored, ...body };
        return json<ConfigPayload>(stored);
      },
    });
    const path = await screen.findByLabelText("Pricing database path");
    await user.type(path, "/a");
    await user.click(save());
    await user.type(path, "b");
    release();

    await waitFor(() => expect(save()).toBeEnabled());
    expect(screen.getByLabelText("Pricing database path")).toHaveValue("/ab");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });
});
