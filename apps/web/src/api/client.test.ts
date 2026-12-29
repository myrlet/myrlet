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

it("uses the bounded webhook routes without a request body", async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}));
  vi.stubGlobal("fetch", fetch);
  const signal = new AbortController().signal;
  await client.listWebhookDeliveries(signal);
  await client.testWebhook("test-id", signal);
  expect(fetch.mock.calls.map(([url, init]) => [url, init.method, init.signal, init.body])).toEqual([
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

it("reads Hub liveness and build identity from the public health route", async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) =>
    Response.json({ status: "ok", version: "0.1.0", revision: "abc123" }));
  vi.stubGlobal("fetch", fetch);
  const { signal } = new AbortController();
  await expect(client.health(signal)).resolves.toEqual({ status: "ok", version: "0.1.0", revision: "abc123" });
  const [url, init] = fetch.mock.calls[0];
  expect(url).toBe("/v1/health");
  expect(init).toMatchObject({ method: "GET", signal, cache: "no-store" });
});

it("does not translate a cancelled download error body into an HTTP failure", async () => {
  const response = new Response(null, { status: 404 });
  const abort = new DOMException("Cancelled", "AbortError");
  vi.spyOn(response, "text").mockRejectedValue(abort);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(response));
  await expect(client.getTaskArchive("a")).rejects.toBe(abort);
});

it("preserves a custom signal reason and skips requests already cancelled", async () => {
  const fetch = vi.fn();
  vi.stubGlobal("fetch", fetch);
  const controller = new AbortController();
  const reason = new Error("superseded");
  controller.abort(reason);
  await expect(client.getPrompt("hub", controller.signal)).rejects.toBe(reason);
  expect(fetch).not.toHaveBeenCalled();
});

it("keeps structured HTTP errors identical for JSON and binary routes", async () => {
  const error = { error: "Conflict", message: "Changed", revision: 7, hint: "Refresh" };
  vi.stubGlobal("fetch", vi.fn(async () => Response.json(error, { status: 409 })));
  for (const read of [() => client.getDocument("hub:memory"), () => client.getTaskArtifact("a", "b")]) {
    await expect(read()).rejects.toMatchObject({ status: 409, code: "Conflict", message: "Changed", revision: 7, hint: "Refresh" });
  }
});

it("keeps an invalid success distinct from a bodyless command or proxy error", async () => {
  vi.stubGlobal("fetch", vi.fn()
    .mockResolvedValueOnce(new Response("<html>"))
    .mockResolvedValueOnce(new Response(null, { status: 204 }))
    .mockResolvedValueOnce(new Response("<html>", { status: 503 }))
    .mockResolvedValueOnce(new Response("<html>", { status: 404 })));
  await expect(client.listRoles()).rejects.toMatchObject({ code: "InvalidResponse", status: 200 });
  await expect(client.revokeWorker("worker")).resolves.toBeUndefined();
  await expect(client.listSchedules()).rejects.toMatchObject({ code: "ServiceUnavailable", status: 503 });
  await expect(client.remoteMcpStatus(new AbortController().signal)).resolves.toBe("Unknown");
});

it("uses one session origin, encoded paths and the same signal across resource domains", async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}));
  vi.stubGlobal("fetch", fetch);
  const hub = new HubClient({ baseUrl: " https://hub.test/// " });
  const { signal } = new AbortController();
  await hub.listDocumentRevisions("space:x:board", 2, signal);
  await hub.listSpaceMessages("x/y", "a=b", signal);
  await hub.getTaskArchive("a/b", signal);
  await hub.getSecurityTrust(signal);
  expect(fetch.mock.calls.map(([url]) => url)).toEqual([
    "https://hub.test/v1/documents/space%3Ax%3Aboard/revisions?revision=2",
    "https://hub.test/v1/spaces/x%2Fy/messages?before=a%3Db&limit=30",
    "https://hub.test/v1/tasks/a%2Fb/archive",
    "https://hub.test/v1/settings/security-trust",
  ]);
  for (const [, init] of fetch.mock.calls) {
    expect(init.signal).toBe(signal);
    expect(init).toMatchObject({ method: "GET", credentials: "same-origin", cache: "no-store" });
  }
  expect(fetch.mock.calls[2][1].headers).toEqual({ Accept: "application/octet-stream, application/json" });
});

it("keeps the session data separate from shared, non-enumerable methods", () => {
  const other = new HubClient({ baseUrl: "/" });
  expect(Object.keys(other)).toEqual(["baseUrl"]);
  expect(other.getSnapshot).toBe(client.getSnapshot);
  expect(Object.keys(HubClient.prototype)).toEqual([]);
});
