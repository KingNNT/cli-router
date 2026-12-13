import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { chooseOption } from "@/test/select";
import { config } from "./accounts/fixtures";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type Section = Schemas["QuotaSectionPayload"];

function setup(current: ConfigPayload, status = 200, message = "") {
  const user = userEvent.setup();
  const bodies: Section[] = [];
  const view = renderApp("/ui/quota", {
    "GET /admin/config": () => json<ConfigPayload>(current),
    "PUT /admin/quota": async (req) => {
      bodies.push((await req.clone().json()) as Section);
      if (status !== 200)
        return json<Schemas["ErrorEnvelope"]>(
          { error: { type: "invalid_request", message } },
          { status },
        );
      return json<ConfigPayload>(current);
    },
  });
  return { user, bodies, ...view };
}

const save = () => screen.getByRole("button", { name: "Save" });

describe("Quota screen", () => {
  it("lists existing quota rules", async () => {
    setup({
      ...config,
      quota: [
        {
          provider: "zai-coder",
          window: "calendar:day",
          max_requests: 100,
          warn_pct: 70,
        },
      ],
    });
    expect(
      await screen.findByLabelText("Credential, rule 1"),
    ).toHaveTextContent("zai-coder");
    expect(screen.getByLabelText("Window, rule 1")).toHaveTextContent(
      "Calendar",
    );
    expect(screen.getByLabelText("Calendar unit, rule 1")).toHaveTextContent(
      "day",
    );
    expect(screen.getByLabelText("Max requests, rule 1")).toHaveValue("100");
    expect(screen.getByLabelText("Warn %, rule 1")).toHaveValue("70");
  });

  it("says saved rules take effect after a restart", async () => {
    const { user, bodies } = setup(config);
    await user.click(
      await screen.findByRole("button", { name: "Add quota rule" }),
    );
    await user.type(screen.getByLabelText("Max requests, rule 1"), "5");
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(await screen.findByText(/Restart required/)).toBeVisible();
    expect(
      screen.getByText(/take effect after the proxy is restarted/),
    ).toBeVisible();
  });

  it("shows no restart notice when the save fails", async () => {
    const { user } = setup(config, 400, "bad window");
    await user.click(
      await screen.findByRole("button", { name: "Add quota rule" }),
    );
    await user.type(screen.getByLabelText("Max requests, rule 1"), "5");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("bad window");
    expect(screen.queryByText(/Restart required/)).not.toBeInTheDocument();
  });

  it("adds a rule with limits and the default warn_pct of 80, then saves the section", async () => {
    const { user, bodies } = setup(config);
    await screen.findByRole("button", { name: "Add quota rule" });
    expect(screen.getByText(/No quota rules/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
    expect(screen.getByLabelText("Warn %, rule 1")).toHaveValue("80");
    await chooseOption(
      user,
      screen.getByLabelText("Credential, rule 1"),
      "zai-coder",
    );
    const rolling = screen.getByLabelText("Rolling window, rule 1");
    await user.clear(rolling);
    await user.type(rolling, "7d");
    await user.type(screen.getByLabelText("Max requests, rule 1"), "500");
    await user.type(screen.getByLabelText("Max input tokens, rule 1"), "1000");
    await user.type(screen.getByLabelText("Max output tokens, rule 1"), "200");
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({
      quota: [
        {
          provider: "zai-coder",
          window: "rolling:7d",
          max_requests: 500,
          max_input_tokens: 1000,
          max_output_tokens: 200,
          warn_pct: 80,
        },
      ],
    });
  });

  it("sends a calendar window and removes a rule", async () => {
    const { user, bodies } = setup({
      ...config,
      quota: [
        { provider: "main-anthropic", window: "rolling:5h", warn_pct: 80 },
        { provider: "zai-coder", window: "rolling:1h", warn_pct: 80 },
      ],
    });
    await screen.findByLabelText("Window, rule 1");
    await chooseOption(
      user,
      screen.getByLabelText("Window, rule 1"),
      "Calendar",
    );
    await chooseOption(
      user,
      screen.getByLabelText("Calendar unit, rule 1"),
      "hour",
    );
    await user.click(screen.getByRole("button", { name: "Delete rule 2" }));
    await user.click(save());

    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].quota).toEqual([
      {
        provider: "main-anthropic",
        window: "calendar:hour",
        max_requests: null,
        max_input_tokens: null,
        max_output_tokens: null,
        warn_pct: 80,
      },
    ]);
  });

  it("rejects a bad window before sending", async () => {
    const { user, bodies } = setup(config);
    await screen.findByRole("button", { name: "Add quota rule" });
    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
    await chooseOption(
      user,
      screen.getByLabelText("Credential, rule 1"),
      "zai-coder",
    );
    const rolling = screen.getByLabelText("Rolling window, rule 1");
    await user.clear(rolling);
    await user.type(rolling, "soon");
    await user.click(save());
    expect(await screen.findByText(/Rolling window must be/)).toBeVisible();
    expect(bodies).toHaveLength(0);
  });

  it("keeps the edits and shows the message on a 400", async () => {
    const { user } = setup(config, 400, "invalid quota: nope");
    await screen.findByRole("button", { name: "Add quota rule" });
    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
    await chooseOption(
      user,
      screen.getByLabelText("Credential, rule 1"),
      "zai-coder",
    );
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "invalid quota: nope",
    );
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });

  it("asks before navigating away with unsaved changes", async () => {
    const { user, router } = setup(config);
    await screen.findByRole("button", { name: "Add quota rule" });
    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
    await user.click(screen.getByRole("link", { name: "Models" }));
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/quota");
  });

  it("does not block navigation after a successful save", async () => {
    let stored = config;
    const user = userEvent.setup();
    const view = renderApp("/ui/quota", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "PUT /admin/quota": async (req) => {
        const body = (await req.json()) as Section;
        stored = { ...stored, ...body };
        return json<ConfigPayload>(stored);
      },
      "GET /admin/status": () => json({}),
    });
    await screen.findByRole("button", { name: "Add quota rule" });
    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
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
    let stored = config;
    const user = userEvent.setup();
    renderApp("/ui/quota", {
      "GET /admin/config": () => json<ConfigPayload>(stored),
      "PUT /admin/quota": async (req) => {
        const body = (await req.json()) as Section;
        await gate;
        stored = { ...stored, ...body };
        return json<ConfigPayload>(stored);
      },
    });
    await screen.findByRole("button", { name: "Add quota rule" });
    await user.click(screen.getByRole("button", { name: "Add quota rule" }));
    await user.click(save());
    await user.type(screen.getByLabelText("Max requests, rule 1"), "7");
    release();

    await waitFor(() => expect(save()).toBeEnabled());
    expect(screen.getByLabelText("Max requests, rule 1")).toHaveValue("7");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });

  it("keeps a window this screen cannot edit and sends it back unchanged", async () => {
    const { user, bodies } = setup({
      ...config,
      quota: [
        { provider: "zai-coder", window: "rolling:90m-ish", warn_pct: 80 },
      ],
    });
    const window = await screen.findByLabelText("Window, rule 1");
    expect(window).toHaveTextContent("custom: rolling:90m-ish");
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();

    await user.type(screen.getByLabelText("Max requests, rule 1"), "5");
    await user.click(save());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0].quota[0].window).toBe("rolling:90m-ish");
  });
});
