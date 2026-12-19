import { createMemoryHistory } from "@tanstack/react-router";
import { render } from "@testing-library/react";
import { vi } from "vitest";
import type { components } from "@/api/schema";
import { App, createQueryClient } from "@/app";
import { createAppRouter } from "@/router";
import { type FakeRoutes, fakeFetch, json } from "./fakeFetch";

type MeResponse = components["schemas"]["MeResponse"];

export const ALL_PERMISSIONS = [
  "credentials.read",
  "credentials.write",
  "keys.manage",
  "llm.invoke:*",
  "models.read",
  "models.write",
  "settings.write",
  "usage.read",
  "usage.read_all",
  "users.manage",
];

/** The signed-in user every test gets unless it overrides `GET /auth/me`. */
export const adminMe: MeResponse = {
  id: 1,
  username: "admin",
  permissions: ALL_PERMISSIONS,
};

/**
 * Renders the full app at `path` (e.g. "/ui/status") against faked routes.
 * `GET /auth/me` answers with `adminMe` unless `routes` overrides it.
 */
export function renderApp(path: string, routes: FakeRoutes) {
  vi.stubGlobal(
    "fetch",
    fakeFetch({ "GET /auth/me": () => json<MeResponse>(adminMe), ...routes }),
  );
  const router = createAppRouter(
    createMemoryHistory({ initialEntries: [path] }),
  );
  const queryClient = createQueryClient(router, {
    queries: { retry: false },
    mutations: { retry: false },
  });
  const result = render(<App router={router} queryClient={queryClient} />);
  return { ...result, router, queryClient };
}
