export type FakeRoutes = Record<
  string,
  (req: Request) => Response | Promise<Response>
>;

const unmatched: string[] = [];

/**
 * A `fetch` replacement keyed by `"METHOD /path"` (query string ignored for
 * matching; the handler gets the full Request). Unmatched requests throw and
 * are recorded so `assertNoUnmatchedRequests` (run after every test) fails.
 */
export function fakeFetch(routes: FakeRoutes): typeof fetch {
  return async (input, init) => {
    const req = new Request(input, init);
    const key = `${req.method} ${new URL(req.url).pathname}`;
    const handler = routes[key];
    if (!handler) {
      unmatched.push(key);
      throw new Error(
        `fakeFetch: unmatched request "${key}". Known routes: ${Object.keys(routes).join(", ")}`,
      );
    }
    return handler(req);
  };
}

export function assertNoUnmatchedRequests(): void {
  if (unmatched.length === 0) return;
  const keys = unmatched.splice(0).join(", ");
  throw new Error(`fakeFetch: unmatched requests during test: ${keys}`);
}

/** JSON response; pass the schema type (`json<StatusResponse>(…)`) to type-check fixtures. */
export function json<T>(body: T, init: ResponseInit = {}): Response {
  return new Response(JSON.stringify(body), {
    ...init,
    headers: { "content-type": "application/json", ...init.headers },
  });
}
