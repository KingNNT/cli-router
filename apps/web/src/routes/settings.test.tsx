import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { config } from "./accounts/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Settings = Schemas["SettingsPayload"];

const current: ConfigPayload = {
  ...config,
  proxy_db: "/data/proxy.db",
  pricing_db: null,
};

/** The config the daemon returns after applying `body`. */
function applied(stored: ConfigPayload, body: Settings): ConfigPayload {
  const { affinity, router, ...rest } = body;
  return {
    ...stored,
    ...rest,
    ...(affinity ? { affinity } : {}),
    ...(router ? { router } : {}),
  };
}

function setup(
  respond?: (body: Settings) => Response,
  managed = false,
  stored: ConfigPayload = current,
) {
  const user = userEvent.setup();
  const bodies: Settings[] = [];
  const view = renderApp("/ui/settings", {
    "GET /admin/config": () => json<ConfigPayload>(stored),
    "GET /admin/status": () => json({ managed_by_container: managed }),
    "PUT /admin/settings": async (req) => {
      const body = (await req.clone().json()) as Settings;
      bodies.push(body);
      return respond?.(body) ?? json<ConfigPayload>(applied(stored, body));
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

    // Nothing was edited, so there is no Save bar and no request is sent.
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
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

  it("sends the original port and paths when a port edit predates the container-managed status", async () => {
    let managed = false;
    const user = userEvent.setup();
    const bodies: Settings[] = [];
    const view = renderApp("/ui/settings", {
      "GET /admin/config": () => json<ConfigPayload>(current),
      "GET /admin/status": () => json({ managed_by_container: managed }),
      "PUT /admin/settings": async (req) => {
        const body = (await req.clone().json()) as Settings;
        bodies.push(body);
        return json<ConfigPayload>(applied(current, body));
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

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      port: 8787,
      proxy_db: "/data/proxy.db",
      affinity: { enabled: true, headers: [] },
      router: { num_retries: 0, request_timeout_secs: null },
    });
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
  });

  it("saves affinity and retries when container-managed, keeping port and paths", async () => {
    const { user, bodies } = setup(undefined, true);
    const retries = await screen.findByLabelText("Retries");
    await screen.findByText(/managed by the Docker setup/);
    expect(retries).toBeEnabled();
    expect(screen.getByLabelText("Port")).toBeDisabled();

    await user.clear(retries);
    await user.type(retries, "2");
    await user.type(screen.getByLabelText("Affinity headers"), "x-session");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      port: 8787,
      proxy_db: "/data/proxy.db",
      affinity: { enabled: true, headers: ["x-session"] },
      router: { num_retries: 2, request_timeout_secs: null },
    });
    expect(await screen.findByText("Settings saved")).toBeInTheDocument();
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
  });

  it("shows affinity and retry settings from the config", async () => {
    setup(undefined, false, {
      ...current,
      affinity: { enabled: false, headers: ["x-session", "x-user"] },
      router: { num_retries: 2, request_timeout_secs: 90 },
    });
    expect(await screen.findByLabelText("Sticky sessions")).not.toBeChecked();
    expect(screen.getByLabelText("Affinity headers")).toHaveValue(
      "x-session\nx-user",
    );
    expect(screen.getByLabelText("Retries")).toHaveValue("2");
    expect(screen.getByLabelText("Request timeout (seconds)")).toHaveValue(
      "90",
    );
  });

  it("saves affinity and router through PUT /admin/settings", async () => {
    const { user, bodies } = setup();
    await user.click(await screen.findByLabelText("Sticky sessions"));
    await user.type(screen.getByLabelText("Affinity headers"), "x-session");
    await user.type(screen.getByLabelText("Retries"), "{Backspace}3");
    await user.type(screen.getByLabelText("Request timeout (seconds)"), "60");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      port: 8787,
      proxy_db: "/data/proxy.db",
      affinity: { enabled: false, headers: ["x-session"] },
      router: { num_retries: 3, request_timeout_secs: 60 },
    });
    expect(await screen.findByText("Settings saved")).toBeInTheDocument();
  });

  it.each([
    ["Retries", "6", "Retries must be a whole number from 0 to 5"],
    ["Request timeout (seconds)", "0", "Timeout must be 1 to 3600 seconds"],
  ])("rejects %s = %s", async (label, value, message) => {
    const { user, bodies } = setup();
    const input = await screen.findByLabelText(label);
    await user.clear(input);
    await user.type(input, value);
    await user.click(save());
    expect(await screen.findByText(message)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("shows a restart notice after saving a changed port", async () => {
    const { user, bodies } = setup();
    const port = await screen.findByLabelText("Port");
    await user.clear(port);
    await user.type(port, "9000");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      port: 9000,
      proxy_db: "/data/proxy.db",
      affinity: { enabled: true, headers: [] },
      router: { num_retries: 0, request_timeout_secs: null },
    });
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
    await user.click(screen.getByRole("link", { name: "Models" }));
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
        stored = applied(stored, body);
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
        stored = applied(stored, body);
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
