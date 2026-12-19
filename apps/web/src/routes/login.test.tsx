import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { adminMe, renderApp } from "@/test/renderApp";
import { config } from "./accounts/fixtures";

type Schemas = components["schemas"];

const unauthorized = () =>
  json({ error: { type: "unauthorized" } }, { status: 401 });

function setup(login: (req: Request) => Response | Promise<Response>) {
  const user = userEvent.setup();
  const bodies: Schemas["LoginRequest"][] = [];
  let signedIn = false;
  const view = renderApp("/ui/login?redirect=%2Fsettings", {
    "GET /auth/me": () =>
      signedIn ? json<Schemas["MeResponse"]>(adminMe) : unauthorized(),
    "POST /auth/login": async (req) => {
      bodies.push(await req.clone().json());
      const res = await login(req);
      signedIn = res.ok;
      return res;
    },
    "GET /admin/config": () => json<Schemas["ConfigPayload"]>(config),
    "GET /admin/status": () => json({}),
  });
  return { user, bodies, ...view };
}

async function signIn(user: ReturnType<typeof userEvent.setup>) {
  await user.type(await screen.findByLabelText("Username"), "admin");
  await user.type(screen.getByLabelText("Password"), "hunter22");
  await user.click(screen.getByRole("button", { name: "Sign in" }));
}

describe("Login screen", () => {
  it("signs in and goes to the redirect target", async () => {
    const { user, bodies, router } = setup(() =>
      json<Schemas["LoginResponse"]>({ token: "t", user: adminMe }),
    );
    await signIn(user);
    await waitFor(() =>
      expect(router.history.location.pathname).toBe("/ui/settings"),
    );
    expect(bodies).toEqual([{ username: "admin", password: "hunter22" }]);
  });

  it("says so when the username or password is wrong", async () => {
    const { user, router } = setup(unauthorized);
    await signIn(user);
    expect(
      await screen.findByText("Wrong username or password"),
    ).toBeInTheDocument();
    expect(router.history.location.pathname).toBe("/ui/login");
  });

  it("says so when rate-limited", async () => {
    const { user } = setup(() =>
      json(
        { error: { type: "rate_limited" } },
        { status: 429, headers: { "retry-after": "60" } },
      ),
    );
    await signIn(user);
    expect(
      await screen.findByText("Too many attempts, try again later"),
    ).toBeInTheDocument();
  });
});
