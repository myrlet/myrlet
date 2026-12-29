// @vitest-environment node

import { afterEach, expect, it, vi } from "vitest";
import { downloadBlob, json } from "./transport";

afterEach(() => vi.unstubAllGlobals());

it("falls back to HTTP status only for unreadable failure bodies", async () => {
  const failure = new Error("body lost");
  vi.stubGlobal("fetch", vi.fn(async () => {
    const response = new Response(null, { status: 503 });
    vi.spyOn(response, "text").mockRejectedValue(failure);
    return response;
  }));
  const expected = { status: 503, code: "ServiceUnavailable" };
  await expect(json("", "GET", "/data")).rejects.toMatchObject(expected);
  await expect(downloadBlob("", "/file")).rejects.toMatchObject(expected);

  const success = new Response();
  vi.spyOn(success, "text").mockRejectedValue(failure);
  vi.stubGlobal("fetch", async () => success);
  await expect(json("", "GET", "/data")).rejects.toBe(failure);
});
