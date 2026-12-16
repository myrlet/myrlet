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

it("uses the Inbox cursor verbatim and only writes the shared read marker", async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}));
  vi.stubGlobal("fetch", fetch);
  await client.listInbox("next+page=", undefined, 3);
  await client.setInboxRead("message/1", false, "operation-1");
  const [url, init] = fetch.mock.calls[0];
  expect(new URL(url, "http://localhost").searchParams.get("cursor")).toBe("next+page=");
  expect(init.method).toBe("GET");
  expect(fetch.mock.calls[1][0]).toContain("/v1/inbox/message%2F1");
  expect(fetch.mock.calls[1][1]).toMatchObject({ method: "PATCH", body: '{"read":false}',
    headers: { "Idempotency-Key": "operation-1" } });
});
