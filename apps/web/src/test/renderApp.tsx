import { QueryClient } from "@tanstack/react-query";
import { createMemoryHistory } from "@tanstack/react-router";
import { render } from "@testing-library/react";
import { vi } from "vitest";
import { App } from "@/app";
import { createAppRouter } from "@/router";
import { type FakeRoutes, fakeFetch } from "./fakeFetch";

/** Renders the full app at `path` (e.g. "/ui/status") against faked admin routes. */
export function renderApp(path: string, routes: FakeRoutes) {
  vi.stubGlobal("fetch", fakeFetch(routes));
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const router = createAppRouter(
    createMemoryHistory({ initialEntries: [path] }),
  );
  const result = render(<App router={router} queryClient={queryClient} />);
  return { ...result, router, queryClient };
}
