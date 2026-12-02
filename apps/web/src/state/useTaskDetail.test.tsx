/**
 * Regression tests for the selected-Task read path.
 *
 * Background refreshes may overlap (a debounced Snapshot refresh, a command's
 * refresh, and a reconnect can all ask at once). Their responses can resolve in
 * any order, so a slower, older read must never overwrite detail a newer read
 * already committed.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import type { TaskReadResponse, TaskRecord, TaskTreeResponse } from "../api/types";
import { useTaskDetail } from "./useTaskDetail";

afterEach(cleanup);

function makeTask(title: string, id = "task-1"): TaskRecord {
  return {
    id,
    rootTaskId: id,
    depth: 1,
    status: "queued",
    ownerWorkerId: null,
    createdAtMs: 1,
    updatedAtMs: 1,
    finishedAtMs: null,
    task: {
      clientRef: null,
      parentTaskId: null,
      sourceTaskId: null,
      dependencies: [],
      workspaceId: "general",
      tags: [],
      title,
      prompt: "",
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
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
  };
}

function readOf(task: TaskRecord): TaskReadResponse {
  return { task, summary: null, related: [], relatedTruncated: false };
}

function treeOf(task: TaskRecord): TaskTreeResponse {
  return {
    rootTaskId: task.rootTaskId,
    tasks: [task],
    related: [],
    relatedTruncated: false,
    truncated: false,
  };
}

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

describe("useTaskDetail background refresh ordering", () => {
  it("keeps the newer detail when two refreshes resolve out of order", async () => {
    const initial = makeTask("initial");
    const getTask = vi.fn(async () => readOf(initial));
    const getTaskTree = vi.fn(async () => treeOf(initial));
    const client = { getTask, getTaskTree } as unknown as HubClient;
    const clientRef: { current: HubClient | null } = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );

    await act(async () => {
      await result.current.selectTask(initial.id);
    });
    expect(result.current.selectedTask?.task.title).toBe("initial");

    const older = deferred<TaskReadResponse>();
    const newer = deferred<TaskReadResponse>();
    getTask
      .mockImplementationOnce(() => older.promise)
      .mockImplementationOnce(() => newer.promise);

    let olderDone: Promise<void> = Promise.resolve();
    let newerDone: Promise<void> = Promise.resolve();
    act(() => {
      olderDone = result.current.refreshSelected();
    });
    act(() => {
      newerDone = result.current.refreshSelected();
    });

    await act(async () => {
      newer.resolve(readOf(makeTask("newer")));
      await newerDone;
    });
    await act(async () => {
      older.resolve(readOf(makeTask("older")));
      await olderDone;
    });

    expect(result.current.selectedTask?.task.title).toBe("newer");
  });
});
