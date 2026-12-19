import createClient from "openapi-fetch";
import type { paths } from "./schema";

// `fetch` delegates at call time so tests can stub `globalThis.fetch`.
export const api = createClient<paths>({
  baseUrl: "",
  // Sends the `llm_hub_session` cookie with every admin/auth request.
  credentials: "same-origin",
  fetch: (request) => globalThis.fetch(request),
});
