import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, vi } from "vitest";
import { assertNoUnmatchedRequests } from "./fakeFetch";

// Node's Request rejects relative URLs; the browser resolves them against the
// page. Mirror the browser so the client's `baseUrl: ""` works under jsdom.
const NativeRequest = globalThis.Request;
globalThis.Request = class extends NativeRequest {
  constructor(input: RequestInfo | URL, init?: RequestInit) {
    super(
      typeof input === "string" ? new URL(input, window.location.href) : input,
      init,
    );
  }
};

// jsdom doesn't implement scrolling; the router calls it on navigation.
window.scrollTo = () => {};

// jsdom has no ResizeObserver; Radix (e.g. Checkbox) measures with it.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  assertNoUnmatchedRequests();
});
