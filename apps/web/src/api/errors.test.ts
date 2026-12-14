import { describe, expect, it } from "vitest";
import { ApiRequestError, apiErrorMessage, unwrap } from "./errors";

const res = (status: number, statusText = "") =>
  new Response(null, { status, statusText });

describe("apiErrorMessage", () => {
  it("uses ErrorEnvelope message", () => {
    const body = { error: { type: "bad_request", message: "name taken" } };
    expect(apiErrorMessage(body, res(400))).toBe("name taken");
  });

  it("falls back to ErrorEnvelope type when message is absent", () => {
    const body = { error: { type: "upstream_unavailable" } };
    expect(apiErrorMessage(body, res(502))).toBe(
      "upstream_unavailable (HTTP 502)",
    );
  });

  it("uses ApiError string", () => {
    expect(apiErrorMessage({ error: "device login failed" }, res(502))).toBe(
      "device login failed",
    );
  });

  it("uses a plain-text body", () => {
    expect(apiErrorMessage("forbidden host\n", res(403))).toBe(
      "forbidden host",
    );
  });

  it("falls back to the HTTP status", () => {
    expect(apiErrorMessage(undefined, res(500, "Internal Server Error"))).toBe(
      "Request failed: HTTP 500 Internal Server Error",
    );
  });
});

describe("unwrap", () => {
  it("returns data on success", () => {
    expect(unwrap({ data: { ok: 1 }, response: res(200) })).toEqual({ ok: 1 });
  });

  it("throws ApiRequestError with status and message on failure", () => {
    const body = { error: { type: "not_found", message: "no such provider" } };
    let thrown: unknown;
    try {
      unwrap({ error: body, response: res(404) });
    } catch (e) {
      thrown = e;
    }
    expect(thrown).toBeInstanceOf(ApiRequestError);
    expect(thrown).toMatchObject({
      status: 404,
      message: "no such provider",
      body,
    });
  });
});
