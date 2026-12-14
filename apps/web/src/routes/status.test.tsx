import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { components } from "@/api/schema";
import { json } from "@/test/fakeFetch";
import { renderApp } from "@/test/renderApp";

type StatusResponse = components["schemas"]["StatusResponse"];

const status: StatusResponse = {
  started_at_ms: 1_765_000_000_000,
  uptime_seconds: 3725,
  total_requests: 42,
  requests_by_status: { completed: 40, errored: 2 },
  requests_by_provider: { anthropic: 30, zai: 12 },
  translations_completed: 3,
  translations_failed: 1,
  translation_directions: { "anthropic→openai": 4 },
  affinity: { enabled: true, headers: ["x-session-id"] },
};

describe("Status screen", () => {
  it("renders uptime and total requests", async () => {
    renderApp("/ui/status", {
      "GET /admin/status": () => json<StatusResponse>(status),
    });

    expect(await screen.findByText("1h 2m")).toBeInTheDocument();
    expect(screen.getByText("42")).toBeInTheDocument();
  });

  it("shows an error banner when the request fails", async () => {
    renderApp("/ui/status", {
      "GET /admin/status": () =>
        json<components["schemas"]["ErrorEnvelope"]>(
          { error: { type: "internal", message: "database is locked" } },
          { status: 500 },
        ),
    });

    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("database is locked");
  });

  it("redirects /ui to /ui/status", async () => {
    const { router } = renderApp("/ui", {
      "GET /admin/status": () => json<StatusResponse>(status),
    });

    expect(await screen.findByText("1h 2m")).toBeInTheDocument();
    expect(router.history.location.pathname).toBe("/ui/status");
  });
});
