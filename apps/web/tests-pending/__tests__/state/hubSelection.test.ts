import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { HubApiError, HubClient } from "../../api/client";
import type { HubEventEnvelope, TaskReadResponse, TaskTreeResponse } from "../../api/types";
import { useHub } from "../../state/useHub";

/** One selected Task record, enough for the detail read to commit. */
function taskRead(id: string): TaskReadResponse {
  return {
    task: {
      id,
      rootTaskId: id,
      depth: 0,
      status: "dispatched",
      ownerWorkerId: null,
      createdAtMs: 0,
      updatedAtMs: 0,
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
      activityCount: 1,
      run: null,
      subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
      task: {
        clientRef: null,
        parentTaskId: null,
        sourceTaskId: null,
        dependencies: [],
        workspaceId: "general",
        tags: [],
        title: id,
        prompt: "",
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
  };
}

function tree(id: string): TaskTreeResponse {
  return {
    rootTaskId: id,
    tasks: [],
    related: [],
    relatedTruncated: false,
    truncated: false,
  };
}

beforeEach(() => {
  vi.spyOn(HubClient.prototype, "getSnapshot").mockResolvedValue({
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 0,
    eventCursor: 0,
    tasksTruncated: false,
    totalTasks: 0,
    workers: [],
    tasks: [],
  });
  vi.spyOn(HubClient.prototype, "getTaskTree").mockImplementation(async (id) => tree(id));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it.each(["stream rejects the token", "refresh finds the task missing"] as const)(
  "clears a pending selection when the %s",
  async (scenario) => {
    let expireStream!: () => void;
    vi.spyOn(HubClient.prototype, "openEvents").mockImplementation(
      () => new Promise((resolve) => { expireStream = () => resolve("unauthorized"); }),
    );
    let finishSelection!: () => void;
    vi.spyOn(HubClient.prototype, "getTask")
      .mockImplementationOnce(() => new Promise((_, reject) => {
        finishSelection = () => reject(new Error("late detail response"));
      }))
      .mockRejectedValueOnce(new HubApiError(404, "NotFound", "Missing task"));

    const { result } = renderHook(useHub);
    await act(async () => { await result.current.connect("", "test-token"); });
    let selection!: Promise<void>;
    act(() => { selection = result.current.selectTask("selected"); });
    expect(result.current.detailLoading).toBe(true);
    expect(result.current.selectedTaskId).toBe("selected");

    if (scenario === "stream rejects the token") {
      await act(async () => { expireStream(); });
      expect(result.current.session).toBeNull();
    } else {
      await act(async () => { await result.current.refresh(); });
      expect(result.current.session).not.toBeNull();
    }
    await act(async () => { finishSelection(); await selection; });
    expect(result.current.selectedTaskId).toBeNull();
    expect(result.current.detailLoading).toBe(false);
    expect(result.current.detailError).toBe(
      scenario === "stream rejects the token" ? null : "This Task no longer exists on the Hub.",
    );
  },
);

it("keeps the new session's selection when an old worker command returns 401", async () => {
  vi.spyOn(HubClient.prototype, "openEvents").mockResolvedValue("aborted");
  vi.spyOn(HubClient.prototype, "getTask").mockRejectedValue(new Error("detail unavailable"));
  let rejectOldCommand!: () => void;
  vi.spyOn(HubClient.prototype, "revokeWorker").mockImplementation(
    () => new Promise((_, reject) => {
      rejectOldCommand = () => reject(new HubApiError(401, "Unauthorized", "Expired"));
    }),
  );
  const { result } = renderHook(useHub);
  await act(async () => { await result.current.connect("", "first-token"); });
  const command = result.current.revokeWorker("worker");
  await act(async () => {
    await result.current.connect("", "second-token");
    await result.current.selectTask("new-selection");
  });
  await act(async () => {
    rejectOldCommand();
    await expect(command).rejects.toMatchObject({ status: 401 });
  });
  expect(result.current.session).not.toBeNull();
  expect(result.current.selectedTaskId).toBe("new-selection");
});

it("keeps the selected Task's hint when another Task's frame lands in the same tick", async () => {
  let emit!: (event: HubEventEnvelope) => void;
  let reconnected = false;
  vi.spyOn(HubClient.prototype, "openEvents").mockImplementation(
    (_cursor, _signal, handlers) => {
      emit = handlers.onEvent;
      // The reconnect hint fires on every stream open, including the first.
      handlers.onOpen?.();
      reconnected = true;
      return new Promise(() => {});
    },
  );
  vi.spyOn(HubClient.prototype, "getTask").mockImplementation(async (id) => taskRead(id));

  const { result } = renderHook(useHub);
  await act(async () => { await result.current.connect("", "burst-token"); });
  await act(async () => { await result.current.selectTask("t1"); });
  expect(reconnected).toBe(true);
  expect(result.current.activityHint).toMatchObject({ taskId: null });
  const before = result.current.activityHint?.revision ?? 0;

  // The browser burst: the selected Task's own frame, then an unrelated one.
  act(() => {
    emit({ seq: 1, kind: "task.activity", createdAtMs: 0, payload: { taskId: "t1" } });
    emit({ seq: 2, kind: "task.activity", createdAtMs: 0, payload: { taskId: "other" } });
  });
  expect(result.current.activityHint?.taskId).toBe("t1");
  expect(result.current.activityHint?.revision).toBeGreaterThan(before);

  // An unselected Task's Activity never replaces the selected hint.
  const selected = result.current.activityHint?.revision;
  act(() => {
    emit({ seq: 3, kind: "task.activity", createdAtMs: 0, payload: { taskId: "other" } });
  });
  expect(result.current.activityHint).toEqual({ taskId: "t1", revision: selected });
});
