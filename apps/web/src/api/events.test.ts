import { describe, expect, it, vi } from "vitest";

import { HubClient } from "./client";
import type { HubStreamEvent } from "./types";

type FetchHandler = (url: string, init: RequestInit) => Response | Promise<Response>;

function readUrl(input: RequestInfo | URL): string {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.toString();
  return input.url;
}

function stubFetch(handler: FetchHandler): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) =>
      handler(readUrl(input), init ?? {}),
    ),
  );
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function streamResponse(chunks: readonly string[]): Response {
  const encoder = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
      controller.close();
    },
  });
  return new Response(stream, {
    status: 200,
    headers: { "Content-Type": "text/event-stream" },
  });
}

describe("HubClient.openEvents", () => {
  const noopHandlers = { onEvent: () => undefined };

  it("subscribes with cookies and accepts split live frames", async () => {
    let seenUrl = "";
    let seenInit: RequestInit = {};
    stubFetch((url, init) => {
      seenUrl = url;
      seenInit = init;
      return streamResponse([
        ": keepalive\n\n",
        'event: task.created\r\ndata: {"kind":"task.created","createdAtMs":1,',
        '"payload":{"taskId":"t1"},"eventSeq":4,"epochId":"epoch-1"}\r\n\r\n',
        'data: {"kind":"task.updated",\ndata: "createdAtMs":2,"payload":null,"eventSeq":5,"epochId":"epoch-1"}\n\n',
        'data: {"kind":"task.activity","createdAtMs":3,"payload":{},"eventSeq":6,"epochId":"epoch-1"}',
      ]);
    });

    const client = new HubClient({ baseUrl: "https://hub.test" });
    const events: HubStreamEvent[] = [];
    const onOpen = vi.fn();

    const outcome = await client.openEvents(new AbortController().signal, {
      ...noopHandlers,
      onOpen,
      onEvent: (event) => events.push(event),
    });

    expect(outcome).toBe("ended");
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(seenUrl).toBe("https://hub.test/v1/events");

    const headers = seenInit.headers as Record<string, string>;
    expect(headers.Authorization).toBeUndefined();
    expect(headers["Last-Event-ID"]).toBeUndefined();
    expect(headers.Accept).toBe("text/event-stream");
    expect(seenInit.credentials).toBe("same-origin");

    expect(events.map((event) => event.kind)).toEqual(["task.created", "task.updated"]);
    expect(events[0]?.eventSeq).toBe(4);
    expect(events[0]?.epochId).toBe("epoch-1");
    expect(events[1]?.eventSeq).toBe(5);
    vi.unstubAllGlobals();
  });

  it("resumes with after_event and epoch query parameters instead of Last-Event-ID", async () => {
    let seenUrl = "";
    let seenInit: RequestInit = {};
    stubFetch((url, init) => {
      seenUrl = url;
      seenInit = init;
      return streamResponse([
        'data: {"kind":"task.failed","createdAtMs":2,"payload":{"data":{"task_id":"t1"}},"eventSeq":8,"epochId":"epoch two"}\n\n',
      ]);
    });

    const client = new HubClient({ baseUrl: "https://hub.test/" });
    const events: HubStreamEvent[] = [];
    const outcome = await client.openEvents(
      new AbortController().signal,
      { onEvent: (event) => events.push(event) },
      { eventSeq: 7, epochId: "epoch two" },
    );

    expect(outcome).toBe("ended");
    expect(seenUrl).toBe("https://hub.test/v1/events?after_event=7&epoch=epoch+two");
    const headers = seenInit.headers as Record<string, string>;
    expect(headers["Last-Event-ID"]).toBeUndefined();
    expect(events).toHaveLength(1);
    expect(events[0]?.eventSeq).toBe(8);
    expect(events[0]?.epochId).toBe("epoch two");
    vi.unstubAllGlobals();
  });

  it("ignores frames without a valid stream position", async () => {
    stubFetch(() => streamResponse([
      'data: {"kind":"task.created","createdAtMs":1,"payload":{}}\n\n',
      'data: {"kind":"task.created","createdAtMs":1,"payload":{},"eventSeq":1,"epochId":""}\n\n',
    ]));

    const client = new HubClient({ baseUrl: "" });
    const onEvent = vi.fn();
    const outcome = await client.openEvents(new AbortController().signal, { onEvent });

    expect(outcome).toBe("ended");
    expect(onEvent).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("reports an unauthorized session on HTTP 401", async () => {
    stubFetch(() => jsonResponse({ error: "Unauthorized", message: "Invalid token." }, 401));

    const onOpen = vi.fn();
    const client = new HubClient({ baseUrl: "" });

    const outcome = await client.openEvents(new AbortController().signal, {
      ...noopHandlers,
      onOpen,
    });

    expect(outcome).toBe("unauthorized");
    expect(onOpen).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});
