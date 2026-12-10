import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "./client";

const client = new HubClient({ baseUrl: "" });
afterEach(() => vi.unstubAllGlobals());

it("maps JSON serialization failure to NetworkError before sending the request", async () => {
  const fetch = vi.fn();
  vi.stubGlobal("fetch", fetch);
  const request = {
    text: "prompt",
    toJSON() {
      throw new Error("unserializable");
    },
  };
  await expect(client.updatePrompt("hub", request)).rejects.toMatchObject({
    status: 0,
    code: "NetworkError",
  });
  expect(fetch).not.toHaveBeenCalled();
});

it("preserves the original abort reason for JSON reads and binary downloads", async () => {
  const abort = new DOMException("Cancelled", "AbortError");
  vi.stubGlobal("fetch", vi.fn().mockRejectedValue(abort));
  await expect(client.getSnapshot()).rejects.toBe(abort);
  await expect(client.getTaskArchive("task_1")).rejects.toBe(abort);
});
