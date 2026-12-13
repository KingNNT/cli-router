import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { components } from "@/api/schema";
import { type FakeRoutes, json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";
import { anthropicCredential, config, kinds } from "./fixtures";
import { MUSE_POLL_MS } from "./MuseLoginDialog";

type Schemas = components["schemas"];
type ConfigPayload = Schemas["ConfigPayload"];
type StartResponse = Schemas["StartOAuthResponse"];
type CompleteRequest = Schemas["CompleteOAuthRequest"];
type CompleteResponse = Schemas["CompleteOAuthResponse"];

const museKind: Schemas["CredentialKindInfo"] = {
  kind: "muse",
  label: "Meta Muse Code",
  default_anthropic_base_url: "https://api.meta.ai",
  default_openai_base_url: "https://api.meta.ai/v1",
  auth_types: ["passthrough", "api_key", "bearer"],
  thinking_levels: [],
  supports_thinking_mode: false,
  supports_format_mode: true,
  supports_sanitize_empty_tools: false,
  suggested_models: [],
  suggested_test_model: null,
  login_flow: "muse_device",
};

const codexCredential: Schemas["CredentialPayload"] = {
  name: "codex-main",
  kind: "codex",
  mode: "enabled",
  enabled: true,
  auth: {
    type: "openai_oauth",
    access_token: "",
    refresh_token: "",
    expires_at_ms: 0,
  },
};

const museCredential: Schemas["CredentialPayload"] = {
  name: "muse-main",
  kind: "muse",
  mode: "enabled",
  enabled: true,
  auth: { type: "passthrough" },
};

const signInConfig: ConfigPayload = {
  ...config,
  credentials: [...(config.credentials ?? []), codexCredential, museCredential],
};

const success: CompleteResponse = {
  success: true,
  error: null,
  config: signInConfig,
  pending: false,
};

/** Records request bodies so tests can assert on what was sent. */
function capture<T>(respond: (n: number) => Response) {
  const bodies: T[] = [];
  const handler = async (req: Request) => {
    bodies.push((await req.json()) as T);
    return respond(bodies.length);
  };
  return { bodies, handler };
}

function renderSignIn(extra: FakeRoutes, opts: { fakeTimers?: boolean } = {}) {
  const user = userEvent.setup(
    opts.fakeTimers ? { advanceTimers: vi.advanceTimersByTime } : {},
  );
  let configFetches = 0;
  const view = renderApp("/ui/credentials", {
    "GET /admin/config": () => {
      configFetches += 1;
      return json<ConfigPayload>(signInConfig);
    },
    "GET /admin/credential-kinds": () =>
      json<Schemas["CredentialKindsResponse"]>({
        kinds: [...kinds.kinds, museKind],
      }),
    ...extra,
  });
  return { user, configFetches: () => configFetches, ...view };
}

async function clickSignIn(
  user: ReturnType<typeof userEvent.setup>,
  name: string,
) {
  await user.click(
    await screen.findByRole("button", { name: `Sign in ${name}` }),
  );
  return screen.findByRole("dialog");
}

describe("Sign in row action", () => {
  it("is shown only for kinds with a login flow", async () => {
    renderSignIn({});
    expect(
      await screen.findByRole("button", { name: "Sign in main-anthropic" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Sign in codex-main" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Sign in muse-main" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Sign in zai-coder" }),
    ).not.toBeInTheDocument();
  });
});

describe("Sign in replacing other credentials", () => {
  const replaces = /Signing in replaces this credential's stored/;

  it("warns when the flow stores a different auth type", async () => {
    vi.stubGlobal(
      "open",
      vi.fn(() => null),
    );
    const { user } = renderSignIn({
      "POST /admin/oauth/anthropic/start": () =>
        json<StartResponse>({ authorization_url: "https://x", state_id: "s" }),
    });
    const dialog = await clickSignIn(user, "main-anthropic");
    expect(
      within(dialog).getByText(
        "Signing in replaces this credential's stored API key auth.",
      ),
    ).toBeInTheDocument();
  });

  it("does not warn when the flow stores the current auth type", async () => {
    const { user } = renderSignIn({
      "POST /admin/oauth/openai/start": () =>
        json<StartResponse>({ authorization_url: "run it", state_id: "" }),
    });
    const dialog = await clickSignIn(user, "codex-main");
    await within(dialog).findByText("run it");
    expect(within(dialog).queryByText(replaces)).not.toBeInTheDocument();
  });

  it("does not warn when the credential holds no stored auth", async () => {
    const { user } = renderSignIn({
      "POST /admin/oauth/muse/start": () =>
        json<StartResponse>({
          authorization_url: "https://auth.meta.com/device",
          state_id: "m",
          user_code: "ABCD",
        }),
    });
    const dialog = await clickSignIn(user, "muse-main");
    expect(within(dialog).queryByText(replaces)).not.toBeInTheDocument();
  });
});

describe("Anthropic sign in", () => {
  const start = (state = "state-123") =>
    capture<Schemas["StartOAuthRequest"]>(() =>
      json<StartResponse>({
        authorization_url: "https://claude.ai/oauth/authorize?x=1",
        state_id: state,
      }),
    );

  it("opens the authorize page, sends the pasted code and closes on success", async () => {
    const open = vi.fn(() => null);
    vi.stubGlobal("open", open);
    const startRoute = start();
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>(success),
    );
    const { user, configFetches } = renderSignIn({
      "POST /admin/oauth/anthropic/start": startRoute.handler,
      "POST /admin/oauth/anthropic/complete": complete.handler,
    });

    const dialog = await clickSignIn(user, "main-anthropic");
    await waitFor(() =>
      expect(open).toHaveBeenCalledWith(
        "https://claude.ai/oauth/authorize?x=1",
        "_blank",
        "noopener",
      ),
    );
    expect(startRoute.bodies).toEqual([{ credential_name: "main-anthropic" }]);
    expect(
      within(dialog).getByRole("link", { name: /sign-in page/i }),
    ).toHaveAttribute("href", "https://claude.ai/oauth/authorize?x=1");

    const fetchesBefore = configFetches();
    await user.type(
      within(dialog).getByLabelText("Authorization code"),
      "the-code#state-123",
    );
    await user.click(within(dialog).getByRole("button", { name: "Sign in" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(complete.bodies).toEqual([
      {
        state_id: "state-123",
        code: "the-code",
        credential_name: anthropicCredential.name,
      },
    ]);
    await waitFor(() => expect(configFetches()).toBeGreaterThan(fetchesBefore));
  });

  it("sends the whole value when the paste has no #", async () => {
    vi.stubGlobal(
      "open",
      vi.fn(() => null),
    );
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>(success),
    );
    const { user } = renderSignIn({
      "POST /admin/oauth/anthropic/start": start().handler,
      "POST /admin/oauth/anthropic/complete": complete.handler,
    });

    const dialog = await clickSignIn(user, "main-anthropic");
    await user.type(
      await within(dialog).findByLabelText("Authorization code"),
      "  just-the-code ",
    );
    await user.click(within(dialog).getByRole("button", { name: "Sign in" }));

    await waitFor(() => expect(complete.bodies).toHaveLength(1));
    expect(complete.bodies[0]?.code).toBe("just-the-code");
  });

  it("keeps the dialog open with the message when the exchange fails, and can start over", async () => {
    vi.stubGlobal(
      "open",
      vi.fn(() => null),
    );
    const startRoute = start();
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>({
        success: false,
        error: "unknown or expired state_id",
        config: null,
        pending: false,
      }),
    );
    const { user } = renderSignIn({
      "POST /admin/oauth/anthropic/start": startRoute.handler,
      "POST /admin/oauth/anthropic/complete": complete.handler,
    });

    const dialog = await clickSignIn(user, "main-anthropic");
    await user.type(
      await within(dialog).findByLabelText("Authorization code"),
      "bad#x",
    );
    await user.click(within(dialog).getByRole("button", { name: "Sign in" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "unknown or expired state_id",
    );
    expect(screen.getByRole("dialog")).toBeInTheDocument();

    await user.click(
      within(dialog).getByRole("button", { name: "Start over" }),
    );
    await waitFor(() => expect(startRoute.bodies).toHaveLength(2));
  });
});

describe("OpenAI (Codex) sign in", () => {
  const instruction =
    "No ~/.codex/auth.json found. Run `codex login` in your terminal first.";

  it("shows the server instruction without opening a window and imports the token", async () => {
    const open = vi.fn(() => null);
    vi.stubGlobal("open", open);
    const startRoute = capture<Schemas["StartOAuthRequest"]>(() =>
      json<StartResponse>({ authorization_url: instruction, state_id: "" }),
    );
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>(success),
    );
    const { user, configFetches } = renderSignIn({
      "POST /admin/oauth/openai/start": startRoute.handler,
      "POST /admin/oauth/openai/complete": complete.handler,
    });

    const dialog = await clickSignIn(user, "codex-main");
    expect(await within(dialog).findByText(instruction)).toBeInTheDocument();
    expect(startRoute.bodies).toEqual([{ credential_name: "codex-main" }]);
    expect(open).not.toHaveBeenCalled();
    expect(within(dialog).queryByRole("link")).not.toBeInTheDocument();

    const fetchesBefore = configFetches();
    await user.click(
      within(dialog).getByRole("button", {
        name: "I've run codex login — import token",
      }),
    );

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(complete.bodies).toEqual([
      { state_id: "", code: "", credential_name: "codex-main" },
    ]);
    await waitFor(() => expect(configFetches()).toBeGreaterThan(fetchesBefore));
  });

  it("keeps the dialog open with the message when the import fails", async () => {
    vi.stubGlobal(
      "open",
      vi.fn(() => null),
    );
    const { user } = renderSignIn({
      "POST /admin/oauth/openai/start": () =>
        json<StartResponse>({ authorization_url: instruction, state_id: "" }),
      "POST /admin/oauth/openai/complete": () =>
        json<CompleteResponse>({
          success: false,
          error: "failed to read ~/.codex/auth.json",
          config: null,
          pending: false,
        }),
    });

    const dialog = await clickSignIn(user, "codex-main");
    await user.click(
      await within(dialog).findByRole("button", {
        name: "I've run codex login — import token",
      }),
    );

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "failed to read ~/.codex/auth.json",
    );
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});

describe("Sign-in failure text", () => {
  it("falls back to Sign-in failed when the server error is empty", async () => {
    const { user } = renderSignIn({
      "POST /admin/oauth/openai/start": () =>
        json<StartResponse>({ authorization_url: "run it", state_id: "" }),
      "POST /admin/oauth/openai/complete": () =>
        json<CompleteResponse>({
          success: false,
          error: "",
          config: null,
          pending: false,
        }),
    });
    const dialog = await clickSignIn(user, "codex-main");
    await user.click(
      await within(dialog).findByRole("button", {
        name: "I've run codex login — import token",
      }),
    );
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Sign-in failed",
    );
  });
});

describe("Muse device sign in", () => {
  afterEach(() => {
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  const museStart = () =>
    capture<Schemas["StartOAuthRequest"]>(() =>
      json<StartResponse>({
        authorization_url: "https://auth.meta.com/oauth/device/?code=ABCD",
        state_id: "muse-state",
        user_code: "ABCD-EFGH",
      }),
    );

  const pending: CompleteResponse = {
    success: false,
    error: "not approved yet — approve in the browser, then retry",
    config: null,
    pending: true,
  };

  it("shows the code with a working copy button and the verification link", async () => {
    const { user } = renderSignIn({
      "POST /admin/oauth/muse/start": museStart().handler,
      "POST /admin/oauth/muse/complete": () => json<CompleteResponse>(pending),
    });

    const dialog = await clickSignIn(user, "muse-main");
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeInTheDocument();
    expect(
      within(dialog).getByRole("link", { name: /auth\.meta\.com/ }),
    ).toHaveAttribute("href", "https://auth.meta.com/oauth/device/?code=ABCD");

    await user.click(within(dialog).getByRole("button", { name: "Copy code" }));
    await expect(navigator.clipboard.readText()).resolves.toBe("ABCD-EFGH");
  });

  it("polls complete while pending, then closes and refreshes config", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const complete = capture<CompleteRequest>((n) =>
      json<CompleteResponse>(n < 3 ? pending : success),
    );
    const { user, configFetches } = renderSignIn(
      {
        "POST /admin/oauth/muse/start": museStart().handler,
        "POST /admin/oauth/muse/complete": complete.handler,
      },
      { fakeTimers: true },
    );

    const dialog = await clickSignIn(user, "muse-main");
    await within(dialog).findByText("ABCD-EFGH");
    expect(complete.bodies).toHaveLength(0);
    const fetchesBefore = configFetches();

    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(complete.bodies).toHaveLength(1));
    expect(
      within(dialog).getByText(/waiting for approval/i),
    ).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(complete.bodies).toHaveLength(2));
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(complete.bodies).toHaveLength(3));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(complete.bodies[0]).toEqual({
      state_id: "muse-state",
      code: "",
      credential_name: "muse-main",
    });
    await waitFor(() => expect(configFetches()).toBeGreaterThan(fetchesBefore));
  });

  it("stops polling when cancelled and when the dialog closes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>(pending),
    );
    const { user } = renderSignIn(
      {
        "POST /admin/oauth/muse/start": museStart().handler,
        "POST /admin/oauth/muse/complete": complete.handler,
      },
      { fakeTimers: true },
    );

    let dialog = await clickSignIn(user, "muse-main");
    await within(dialog).findByText("ABCD-EFGH");
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(complete.bodies).toHaveLength(1));

    await user.click(
      within(dialog).getByRole("button", { name: "Stop checking" }),
    );
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS * 3));
    expect(complete.bodies).toHaveLength(1);

    await user.click(
      within(dialog).getByRole("button", { name: "Check again" }),
    );
    await waitFor(() => expect(complete.bodies).toHaveLength(2));

    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS * 3));
    expect(complete.bodies).toHaveLength(2);

    // Reopening starts a fresh login.
    dialog = await clickSignIn(user, "muse-main");
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeInTheDocument();
  });

  it("keeps Check again disabled while a stopped check is still in flight", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const inFlight: Array<(r: Response) => void> = [];
    const bodies: CompleteRequest[] = [];
    const { user } = renderSignIn(
      {
        "POST /admin/oauth/muse/start": museStart().handler,
        "POST /admin/oauth/muse/complete": async (req) => {
          bodies.push((await req.json()) as CompleteRequest);
          return new Promise<Response>((resolve) => inFlight.push(resolve));
        },
      },
      { fakeTimers: true },
    );

    const dialog = await clickSignIn(user, "muse-main");
    await within(dialog).findByText("ABCD-EFGH");
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(inFlight).toHaveLength(1));

    await user.click(
      within(dialog).getByRole("button", { name: "Stop checking" }),
    );
    const checkAgain = within(dialog).getByRole("button", {
      name: "Check again",
    });
    expect(checkAgain).toBeDisabled();

    await act(async () => inFlight[0]?.(json<CompleteResponse>(pending)));
    await waitFor(() => expect(checkAgain).toBeEnabled());
    expect(bodies).toHaveLength(1);
  });

  it("closes when a check that finished after Stop was approved", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const inFlight: Array<(r: Response) => void> = [];
    const { user } = renderSignIn(
      {
        "POST /admin/oauth/muse/start": museStart().handler,
        "POST /admin/oauth/muse/complete": () =>
          new Promise<Response>((resolve) => inFlight.push(resolve)),
      },
      { fakeTimers: true },
    );

    const dialog = await clickSignIn(user, "muse-main");
    await within(dialog).findByText("ABCD-EFGH");
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));
    await waitFor(() => expect(inFlight).toHaveLength(1));
    await user.click(
      within(dialog).getByRole("button", { name: "Stop checking" }),
    );

    await act(async () => inFlight[0]?.(json<CompleteResponse>(success)));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });

  it("stops and shows the message when the login fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const complete = capture<CompleteRequest>(() =>
      json<CompleteResponse>({
        success: false,
        error: "device code expired",
        config: null,
        pending: false,
      }),
    );
    const { user } = renderSignIn(
      {
        "POST /admin/oauth/muse/start": museStart().handler,
        "POST /admin/oauth/muse/complete": complete.handler,
      },
      { fakeTimers: true },
    );

    const dialog = await clickSignIn(user, "muse-main");
    await within(dialog).findByText("ABCD-EFGH");
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "device code expired",
    );
    await act(() => vi.advanceTimersByTimeAsync(MUSE_POLL_MS * 3));
    expect(complete.bodies).toHaveLength(1);
    expect(
      within(dialog).getByRole("button", { name: "Start over" }),
    ).toBeInTheDocument();
  });

  it("shows the server message when start returns 502", async () => {
    const { user } = renderSignIn({
      "POST /admin/oauth/muse/start": () =>
        json<Schemas["ApiError"]>(
          { error: "Meta device login failed: connection refused" },
          { status: 502 },
        ),
    });

    const dialog = await clickSignIn(user, "muse-main");
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Meta device login failed: connection refused",
    );
  });
});
