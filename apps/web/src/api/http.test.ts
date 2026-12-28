// @vitest-environment node

/**
 * The shared Hub error parser and the `HubApiError` shape every call and stream uses.
 */

import { describe, expect, it } from "vitest";

import { errorFromBody, HubApiError, readErrorFields } from "./http";

describe("readErrorFields", () => {
  it("keeps every optional corrective field the Hub sends", () => {
    const fields = readErrorFields({
      error: "InvalidInput",
      message: "limit must be between 1 and 2000, got 0",
      hint: "pass limit as an integer between 1 and 2000",
      field: "limit",
      param: "limit",
      requestId: "req_abc",
    });
    expect(fields).toEqual({
      code: "InvalidInput",
      message: "limit must be between 1 and 2000, got 0",
      hint: "pass limit as an integer between 1 and 2000",
      field: "limit",
      param: "limit",
      requestId: "req_abc",
    });
  });

  it("ignores a non-object body", () => {
    expect(readErrorFields(undefined)).toEqual({});
    expect(readErrorFields("text")).toEqual({});
  });
});

describe("HubApiError", () => {
  it("carries the parsed details and keeps the Hub message", () => {
    const error = errorFromBody(400, {
      error: "InvalidInput",
      message: "the reason is too long",
      hint: "keep it under 2000 characters",
      field: "reason",
      param: "reason",
    });
    expect(error).toBeInstanceOf(HubApiError);
    expect(error.status).toBe(400);
    expect(error.code).toBe("InvalidInput");
    expect(error.message).toBe("the reason is too long");
    expect(error.hint).toBe("keep it under 2000 characters");
    expect(error.field).toBe("reason");
    expect(error.param).toBe("reason");
    expect(error.requestId).toBeUndefined();
    expect(error.describe()).toBe(
      "the reason is too long — hint: keep it under 2000 characters — param: reason",
    );
  });

  it("falls back to a default code when the body is absent", () => {
    const error = errorFromBody(503, undefined);
    expect(error.code).toBe("ServiceUnavailable");
    expect(error.message).toBe("The Hub returned status 503.");
    expect(error.describe()).toBe("The Hub returned status 503.");
  });

  it("exposes a 5xx request id for log correlation", () => {
    const error = new HubApiError(500, "InternalError", "the hub could not complete", {
      requestId: "req_123",
    });
    expect(error.requestId).toBe("req_123");
    expect(error.describe()).toContain("requestId: req_123");
  });
});
