import "@testing-library/jest-dom/vitest";
import { cleanup, configure } from "@testing-library/react";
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

// Lazy route chunks can load slowly under CPU load (e.g. beside cargo test).
configure({ asyncUtilTimeout: 5000 });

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

// jsdom lacks matchMedia (the sidebar's mobile check) and the pointer-capture /
// scrollIntoView APIs Radix Select calls.
window.matchMedia ??= (query: string) =>
  ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }) as MediaQueryList;
Element.prototype.hasPointerCapture ??= () => false;
Element.prototype.releasePointerCapture ??= () => {};
Element.prototype.scrollIntoView ??= () => {};
