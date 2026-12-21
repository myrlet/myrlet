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

it("encodes full-text queries and uses the bounded webhook routes without a request body", async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}));
  vi.stubGlobal("fetch", fetch);
  const signal = new AbortController().signal;
  await client.search("#482 & 合并", signal);
  await client.listWebhookDeliveries(signal);
  await client.testWebhook("test-id", signal);
  expect(fetch.mock.calls.map(([url, init]) => [url, init.method, init.signal, init.body])).toEqual([
    ["/v1/search?q=%23482+%26+%E5%90%88%E5%B9%B6&limit=20", "GET", signal, undefined],
    ["/v1/webhook-deliveries", "GET", signal, undefined],
    ["/v1/webhooks/test-id/test", "POST", signal, undefined],
  ]);
});

it("distinguishes Hub MCP responses from a proxy error", async () => {
  const fetch = vi.fn().mockResolvedValueOnce(new Response(null, { status: 405, headers: { Allow: "POST" } }))
    .mockResolvedValueOnce(Response.json({ error: "NotFound" }, { status: 404 }))
    .mockResolvedValueOnce(new Response(null, { status: 503 }));
  vi.stubGlobal("fetch", fetch);
  const signal = new AbortController().signal;
  for (const expected of ["Enabled", "Disabled", "Unknown"]) expect(await client.remoteMcpStatus(signal)).toBe(expected);
});
