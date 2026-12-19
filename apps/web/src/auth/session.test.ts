import { describe, expect, it } from "vitest";
import { safeRedirect } from "@/auth/session";

describe("safeRedirect", () => {
  it("keeps an in-app path", () => {
    expect(safeRedirect("/keys?page=2#top")).toBe("/keys?page=2#top");
  });

  it.each([
    undefined,
    "keys",
    "//evil.example",
    "/\\evil.example",
    "\\/evil.example",
    "/\t/evil.example",
    "https://evil.example/",
    "/login?next=/x",
  ])("falls back to /status for %j", (redirect) => {
    expect(safeRedirect(redirect)).toBe("/status");
  });
});
