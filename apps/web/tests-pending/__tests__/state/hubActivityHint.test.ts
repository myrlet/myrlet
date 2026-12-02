/**
 * Activity invalidation at the live Hub session seam: a `task.activity` frame
 * for the selected Task becomes a hint, a frame for any other Task is ignored,
 * a reconnect becomes a "recheck" hint, and a new session drops the previous
 * hint. Nothing here polls, and no hint is ever trusted as state.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../../api/client";
import { useHub } from "../../state/useHub";
import { jsonResponse, stubFetch } from "../support/hub";

/**
 * Make `selectTask` succeed for any ID. A detail read returning `task: null`
 * would make the hook treat the Task as missing and clear the selection.
 */
function stubSelectedTask(): void {
  vi.spyOn(HubClient.prototype, "getTask").mockImplementation(async (taskId) => ({
    task: {
      id: taskId,
      rootTaskId: taskId,
      depth: 1,
      status: "queued",
      ownerWorkerId: null,
      createdAtMs: 1,
      updatedAtMs: 1,
      finishedAtMs: null,
      claimedWorkerId: null,
      slotId: null,
      executorKind: null,
      claimedAtMs: null,
      cancelState: null,
      cancelReason: null,
      progress: null,
      blockedBy: [],
      resultMarkdown: null,
      resultSha256: null,
      resultRecordedAtMs: null,
      harnessSummary: null,
      activityCount: 0,
      run: null,
      subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
      task: {
        clientRef: null,
        parentTaskId: null,
        sourceTaskId: null,
        dependencies: [],
        workspaceId: "general",
        tags: [],
        title: taskId,
        prompt: `Work on ${taskId}.`,
        input: null,
        expectedOutput: null,
        externalReferences: [],
        routing: {},
        execution: {},
        metadata: {},
      },
    },
    summary: null,
    related: [],
    relatedTruncated: false,
  }));
  vi.spyOn(HubClient.prototype, "getTaskTree").mockResolvedValue({
    rootTaskId: "root",
    tasks: [],
    related: [],
    relatedTruncated: false,
    truncated: false,
  });
}

/** One SSE frame as the Hub writes it: `id:` plus a JSON `data:` envelope. */
function frame(seq: number, kind: string, payload: unknown): string {
  return `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, createdAtMs: 1, payload })}\n\n`;
}

/**
 * A Hub stub whose event stream the test keeps open and can reconnect.
 * Each request records how many streams are open so a reconnect is observable.
 */
function installHub() {
  const controllers: ReadableStreamDefaultController<Uint8Array>[] = [];
  const encoder = new TextEncoder();
  let snapshotReads = 0;

  stubFetch((url) => {
    const path = url.replace(/^https?:\/\/[^/]+/, "").split("?")[0];
    if (path === "/v1/events") {
      return new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controllers.push(controller);
          },
        }),
        { status: 200, headers: { "Content-Type": "text/event-stream" } },
      );
    }
    if (path === "/v1/snapshot") {
      snapshotReads += 1;
      return jsonResponse({
        schemaVersion: "myrlet.snapshot/v1",
        generatedAtMs: 0,
        eventCursor: 0,
        tasksTruncated: false,
        totalTasks: 0,
        workers: [],
        tasks: [],
      });
    }
    if (path === "/v1/settings/security-trust") {
      return jsonResponse({ requireWorkerApproval: true });
    }
    if (path === "/v1/capabilities") {
      return jsonResponse({ capabilities: [] });
    }
    return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
  });

  return {
    push: (text: string) => controllers[controllers.length - 1]?.enqueue(encoder.encode(text)),
    drop: () => controllers[controllers.length - 1]?.close(),
    streams: () => controllers.length,
    snapshotReads: () => snapshotReads,
  };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("useHub Activity hint", () => {
  it("records a task.activity hint for the selected Task", async () => {
    const hub = installHub();
    const { result } = renderHook(useHub);
    await act(async () => {
      await result.current.connect("", "{{SECRET_token}}");
    });
    // Connecting opens the stream, which is itself the first "recheck" hint.
    expect(result.current.activityHint?.taskId).toBeNull();

    // Select t1, then let the Hub report Activity for it.
    stubSelectedTask();
    await act(async () => {
      await result.current.selectTask("t1");
    });
    await act(async () => {
      hub.push(frame(5, "task.activity", { taskId: "t1" }));
    });

    expect(result.current.activityHint?.taskId).toBe("t1");
    const revision = result.current.activityHint?.revision ?? 0;
    expect(revision).toBeGreaterThan(0);

    // A frame for another Task never replaces this selection's hint.
    await act(async () => {
      hub.push(frame(6, "task.activity", { taskId: "t2" }));
    });
    expect(result.current.activityHint?.taskId).toBe("t1");
    expect(result.current.activityHint?.revision).toBe(revision);
  });

  it("ignores an unrelated frame as an Activity hint", async () => {
    const hub = installHub();
    const { result } = renderHook(useHub);
    await act(async () => {
      await result.current.connect("", "{{SECRET_token}}");
    });

    stubSelectedTask();
    await act(async () => {
      await result.current.selectTask("t1");
    });
    await act(async () => {
      hub.push(frame(7, "task.progress", { taskId: "t1" }));
      hub.push(frame(8, "task.result", { taskId: "t1" }));
    });

    // Only the stream-open recheck, never a hint derived from these frames.
    expect(result.current.activityHint?.taskId).toBeNull();
    expect(result.current.activityHint?.revision).toBe(1);
  });

  it("asks for a recheck after a reconnect, and only for its own session", async () => {
    const hub = installHub();
    const { result } = renderHook(useHub);
    await act(async () => {
      await result.current.connect("", "{{SECRET_token}}");
    });
    expect(hub.streams()).toBe(1);
    const firstRecheck = result.current.activityHint?.revision ?? 0;

    // End the stream; the reconnect loop reopens it and rechecks Activity.
    await act(async () => {
      hub.drop();
      await new Promise((resolve) => window.setTimeout(resolve, 1_200));
    });

    expect(hub.streams()).toBeGreaterThan(1);
    expect(result.current.activityHint?.taskId).toBeNull();
    expect(result.current.activityHint?.revision ?? 0).toBeGreaterThan(firstRecheck);

    // A later frame for the selected Task names it again.
    stubSelectedTask();
    await act(async () => {
      await result.current.selectTask("t3");
    });
    await act(async () => {
      hub.push(frame(20, "task.activity", { taskId: "t3" }));
    });
    expect(result.current.activityHint?.taskId).toBe("t3");
  });

  it("drops the previous session's hint on disconnect", async () => {
    const hub = installHub();
    const { result } = renderHook(useHub);
    await act(async () => {
      await result.current.connect("", "{{SECRET_token}}");
    });
    stubSelectedTask();
    await act(async () => {
      await result.current.selectTask("t1");
    });
    await act(async () => {
      hub.push(frame(9, "task.activity", { taskId: "t1" }));
    });
    expect(result.current.activityHint?.taskId).toBe("t1");

    act(() => {
      result.current.disconnect();
    });
    expect(result.current.activityHint).toBeNull();
  });
});
