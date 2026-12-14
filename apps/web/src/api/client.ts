import createClient from "openapi-fetch";
import type { paths } from "./schema";

// `fetch` delegates at call time so tests can stub `globalThis.fetch`.
export const api = createClient<paths>({
  baseUrl: "",
  fetch: (request) => globalThis.fetch(request),
});
