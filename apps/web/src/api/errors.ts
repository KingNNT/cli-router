/** Error thrown by `unwrap` for any non-2xx admin API response. */
export class ApiRequestError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(message: string, status: number, body: unknown) {
    super(message);
    this.name = "ApiRequestError";
    this.status = status;
    this.body = body;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

/**
 * Human message from an admin error body. Handles `ErrorEnvelope`
 * (`{error:{type,message?}}`), `ApiError` (`{error:string}`), plain-text
 * bodies, and falls back to the HTTP status.
 */
export function apiErrorMessage(body: unknown, response: Response): string {
  if (isRecord(body)) {
    const error = body.error;
    if (typeof error === "string" && error) return error;
    if (isRecord(error)) {
      if (typeof error.message === "string" && error.message)
        return error.message;
      if (typeof error.type === "string" && error.type) {
        return `${error.type} (HTTP ${response.status})`;
      }
    }
  }
  if (typeof body === "string" && body.trim()) return body.trim();
  const statusText = response.statusText ? ` ${response.statusText}` : "";
  return `Request failed: HTTP ${response.status}${statusText}`;
}

/** Message for any thrown value, for display in `ErrorBanner`. */
export function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  return "Unknown error";
}

type ClientResult<T> = { data?: T; error?: unknown; response: Response };

/** Returns `data` from an openapi-fetch result, or throws `ApiRequestError`. */
export function unwrap<T>(result: ClientResult<T>): T {
  const { data, error, response } = result;
  if (!response.ok || error !== undefined) {
    throw new ApiRequestError(
      apiErrorMessage(error, response),
      response.status,
      error,
    );
  }
  return data as T;
}

/** True for an `ApiRequestError` with HTTP status `status`. */
export function hasStatus(error: unknown, status: number): boolean {
  return error instanceof ApiRequestError && error.status === status;
}
