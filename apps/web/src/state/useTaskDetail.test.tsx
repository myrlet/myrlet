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
import { HubApiError } from "../api/http";
import type { TaskReadResponse, TaskRecord, TaskTreeResponse } from "../api/types";
import { deferred, makeTaskRecord, makeSnapshot } from "../test/fixtures";
import { useTaskDetail } from "./useTaskDetail";

afterEach(cleanup);

/**
 * A Hub session fake exposing only the two reads `useTaskDetail` performs.
 * The parameter type type-checks each fake against the real `HubClient`
 * signatures; `HubClient`'s private request plumbing rules out a structural
 * object, so the verified fake is widened once here.
 */
function detailClient(reads: Pick<HubClient, "getTask" | "getTaskTree">): HubClient {
  return reads as HubClient;
}

function readOf(task: TaskRecord): TaskReadResponse {
  return { task, related: [], relatedTruncated: false };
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

function renderTaskDetail(task: TaskRecord) {
  const getTask = vi.fn(async () => readOf(task));
  const getTree = vi.fn(async () => treeOf(task));
  const client = detailClient({ getTask, getTaskTree: getTree });
  const clientRef = { current: client };

  const { result } = renderHook(() =>
    useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
  );
  return { result, getTask, getTree };
}

describe("useTaskDetail background refresh ordering", () => {
  it("keeps the newer detail when two refreshes resolve out of order", async () => {
    const initial = makeTaskRecord("task-1", { task: { title: "initial" } });
    const getTask = vi.fn(async () => readOf(initial));
    const getTaskTree = vi.fn(async () => treeOf(initial));
    const client = detailClient({ getTask, getTaskTree });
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
      newer.resolve(readOf(makeTaskRecord("task-1", { task: { title: "newer" } })));
      await newerDone;
    });
    await act(async () => {
      older.resolve(readOf(makeTaskRecord("task-1", { task: { title: "older" } })));
      await olderDone;
    });

    expect(result.current.selectedTask?.task.title).toBe("newer");
  });
});

describe("useTaskDetail read path", () => {
  it("supplements a clipped root walk with the selected branch's direct children", async () => {
    const selected = makeTaskRecord("branch", { rootTaskId: "root" });
    const child = makeSnapshot("late", { parentTaskId: "branch" });
    const readTaskSummaries = vi.fn().mockResolvedValue({ tasks: [child], truncated: false });
    const client = {
      getTask: vi.fn(async () => readOf(selected)),
      getTaskTree: vi.fn(async () => ({ ...treeOf(selected), tasks: [], truncated: true })),
      readTaskSummaries,
    } as unknown as HubClient;
    const { result } = renderHook(() => useTaskDetail({ clientRef: { current: client }, onAuthFailure: vi.fn() }));
    await act(async () => result.current.selectTask("branch"));
    expect(readTaskSummaries).toHaveBeenCalledWith("branch", expect.any(AbortSignal));
    expect(result.current.selectedTree).toMatchObject({ truncated: true, childSummaries: [child] });
  });

  it("reads the selected task and then its root tree at depth 5 with a 200-task limit", async () => {
    const child = makeTaskRecord("child", {
      rootTaskId: "root",
      depth: 1,
      task: { title: "child" },
    });
    const { result, getTask, getTree } = renderTaskDetail(child);
    await act(async () => {
      await result.current.selectTask("child");
    });

    expect(getTask).toHaveBeenCalledWith("child", expect.any(AbortSignal));
    expect(getTree).toHaveBeenCalledWith(
      "root",
      "descendants",
      5,
      200,
      expect.any(AbortSignal),
    );
    expect(result.current.selectedTask?.id).toBe("child");
    expect(result.current.selectedTree?.rootTaskId).toBe("root");
    expect(result.current.detailLoading).toBe(false);
    expect(result.current.detailError).toBeNull();
  });

  it("skips the tree read for an invalidation that cannot change hierarchy", async () => {
    const task = makeTaskRecord("task-1", { task: { title: "record" } });
    const { result, getTask, getTree } = renderTaskDetail(task);
    await act(async () => {
      await result.current.selectTask(task.id);
    });
    getTask.mockClear();
    getTree.mockClear();

    await act(async () => {
      await result.current.refreshSelected(false);
    });

    expect(getTask).toHaveBeenCalledTimes(1);
    expect(getTree).not.toHaveBeenCalled();
    expect(result.current.selectedTree).not.toBeNull();
  });

  it.each(["current", "replaced"])(
    "handles a late tree 401 from a %s Hub session",
    async (session) => {
      const task = makeTaskRecord("child", { task: { title: "child" } });
      const getTask = vi.fn(async () => readOf(task));
      const getTree = vi.fn(async () => treeOf(task));
      const client = detailClient({ getTask, getTaskTree: getTree });
      const clientRef: { current: HubClient | null } = { current: client };
      const onAuthFailure = vi.fn();

      const { result } = renderHook(() => useTaskDetail({ clientRef, onAuthFailure }));

      let rejectTree!: (error: Error) => void;
      getTree.mockImplementationOnce(
        () => new Promise<TaskTreeResponse>((_resolve, reject) => { rejectTree = reject; }),
      );
      let read!: Promise<void>;
      await act(async () => {
        read = result.current.selectTask("child");
      });
      expect(result.current.selectedTask?.id).toBe("child");
      expect(result.current.detailLoading).toBe(true);

      if (session === "replaced") {
        clientRef.current = detailClient({ getTask, getTaskTree: getTree });
      }
      await act(async () => {
        rejectTree(new HubApiError(401, "Unauthorized", "Expired"));
        await read;
      });

      if (session === "current") {
        expect(onAuthFailure).toHaveBeenCalledWith(client);
        expect(result.current.selectedTask).toBeNull();
        expect(result.current.detailLoading).toBe(false);
      } else {
        expect(onAuthFailure).not.toHaveBeenCalled();
      }
      expect(result.current.detailError).toBeNull();
    },
  );

  it("drops a Task read that resolves after another Task is selected", async () => {
    const pending = new Map<string, (task: TaskReadResponse) => void>();
    const getTask = vi.fn(
      (taskId: string) =>
        new Promise<TaskReadResponse>((resolve) => {
          pending.set(taskId, resolve);
        }),
    );
    const getTree = vi.fn(async () => treeOf(makeTaskRecord("root")));
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );

    let first!: Promise<void>;
    act(() => { first = result.current.selectTask("t1"); });
    let second!: Promise<void>;
    act(() => { second = result.current.selectTask("t2"); });

    await act(async () => {
      pending.get("t2")?.(readOf(makeTaskRecord("t2", { task: { title: "t2" } })));
      await second;
    });
    await act(async () => {
      pending.get("t1")?.(readOf(makeTaskRecord("t1", { task: { title: "t1" } })));
      await first;
    });
    expect(result.current.selectedIdRef.current).toBe("t2");
    expect(result.current.selectedTask?.id).toBe("t2");
  });

  it("never shows a stale error from an abandoned selection", async () => {
    let rejectFirst!: (error: Error) => void;
    const getTask = vi
      .fn()
      .mockImplementationOnce(
        () => new Promise<TaskReadResponse>((_resolve, reject) => { rejectFirst = reject; }),
      )
      .mockResolvedValueOnce(readOf(makeTaskRecord("t2", { task: { title: "t2" } })));
    const getTree = vi.fn(async () => treeOf(makeTaskRecord("root")));
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );

    let first!: Promise<void>;
    act(() => { first = result.current.selectTask("t1"); });
    let second!: Promise<void>;
    act(() => { second = result.current.selectTask("t2"); });
    await act(async () => { await second; });

    await act(async () => {
      rejectFirst(new Error("stale failure"));
      await first;
    });
    expect(result.current.selectedTask?.id).toBe("t2");
    expect(result.current.detailError).toBeNull();
  });

  it("drops a Task read that resolves after the Hub session is replaced", async () => {
    let resolveTask!: (task: TaskReadResponse) => void;
    const getTask = vi.fn(
      () => new Promise<TaskReadResponse>((resolve) => { resolveTask = resolve; }),
    );
    const getTree = vi.fn(async () => treeOf(makeTaskRecord("root")));
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef: { current: HubClient | null } = { current: client };
    const onAuthFailure = vi.fn();

    const { result } = renderHook(() => useTaskDetail({ clientRef, onAuthFailure }));

    let read!: Promise<void>;
    act(() => { read = result.current.selectTask("t1"); });
    clientRef.current = detailClient({ getTask, getTaskTree: getTree });
    await act(async () => {
      resolveTask(readOf(makeTaskRecord("t1", { task: { title: "t1" } })));
      await read;
    });

    expect(result.current.selectedTask).toBeNull();
    expect(result.current.selectedTree).toBeNull();
    expect(onAuthFailure).not.toHaveBeenCalled();
  });

  it("keeps the foreground spinner off while a background read is in flight", async () => {
    const task = makeTaskRecord("t1", { task: { title: "t1" } });
    const { result, getTask } = renderTaskDetail(task);
    await act(async () => {
      await result.current.selectTask("t1");
    });

    let release!: (task: TaskReadResponse) => void;
    getTask.mockImplementationOnce(
      () => new Promise<TaskReadResponse>((resolve) => { release = resolve; }),
    );
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refreshSelected(); });
    expect(result.current.detailLoading).toBe(false);

    await act(async () => {
      release(readOf(task));
      await refresh;
    });
    expect(result.current.detailLoading).toBe(false);
    expect(result.current.selectedTask?.id).toBe("t1");
  });
});

describe("useTaskDetail full read and detail-only invalidation", () => {
  it("finishes the foreground selection before one trailing full refresh", async () => {
    const task = makeTaskRecord("first");
    const initial = deferred<TaskReadResponse>();
    const getTask = vi.fn<HubClient["getTask"]>().mockReturnValueOnce(initial.promise)
      .mockResolvedValue(readOf(makeTaskRecord("first", { task: { title: "updated" } })));
    const getTaskTree = vi.fn(async () => treeOf(task));
    const clientRef = { current: detailClient({ getTask, getTaskTree }) };
    const { result } = renderHook(() => useTaskDetail({ clientRef, onAuthFailure: vi.fn() }));
    let selecting!: Promise<void>;
    act(() => { selecting = result.current.selectTask(task.id); });
    await act(async () => {
      await result.current.refreshSelected(true);
      await result.current.refreshSelected(false);
    });
    expect(getTask.mock.calls[0][1]?.aborted).toBe(false);
    expect(result.current.detailLoading).toBe(true);
    await act(async () => { initial.resolve(readOf(task)); await selecting; });
    expect(getTask).toHaveBeenCalledTimes(2);
    expect(getTaskTree).toHaveBeenCalledTimes(2);
    expect(result.current.selectedTask?.task.title).toBe("updated");
    expect(result.current.detailLoading).toBe(false);
  });

  it("ignores a superseded 404 even before the replacement record resolves", async () => {
    const task = makeTaskRecord("selected");
    const { result, getTask } = renderTaskDetail(task);
    await act(() => result.current.selectTask(task.id));
    const older = deferred<TaskReadResponse>();
    const newer = deferred<TaskReadResponse>();
    getTask.mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise);
    let first!: Promise<void>, second!: Promise<void>;
    act(() => {
      first = result.current.refreshSelected();
      second = result.current.refreshSelected();
    });
    await act(async () => { older.reject(new HubApiError(404, "NotFound", "missing")); await first; });
    expect(result.current.detailError).toBeNull();
    await act(async () => { newer.resolve(readOf(task)); await second; });
    expect(result.current.selectedTask).toBe(task);
  });

  it("keeps loading until the delayed Tree arrives on the initial full read", async () => {
    const task = makeTaskRecord("child", {
      rootTaskId: "root",
      depth: 1,
      task: { title: "child" },
    });
    const getTask = vi.fn(async () => readOf(task));
    const tree = deferred<TaskTreeResponse>();
    const getTree = vi.fn(() => tree.promise);
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );

    let select!: Promise<void>;
    act(() => { select = result.current.selectTask("child"); });
    await act(async () => { await Promise.resolve(); });

    expect(result.current.selectedTask?.id).toBe("child");
    expect(result.current.selectedTree).toBeNull();
    expect(result.current.detailLoading).toBe(true);

    await act(async () => {
      tree.resolve(treeOf(task));
      await select;
    });
    expect(result.current.selectedTree).not.toBeNull();
    expect(result.current.detailLoading).toBe(false);
  });

  it("does not let a detail-only invalidation cancel a pending Tree read", async () => {
    const task = makeTaskRecord("child", {
      rootTaskId: "root",
      depth: 1,
      task: { title: "child" },
    });
    const getTask = vi.fn(async () => readOf(task));
    const tree = deferred<TaskTreeResponse>();
    const signals: (AbortSignal | undefined)[] = [];
    const getTree = vi.fn(
      (
        _root: string,
        _direction?: string,
        _depth?: number,
        _limit?: number,
        signal?: AbortSignal,
      ) => {
        signals.push(signal);
        return tree.promise;
      },
    );
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );

    let select!: Promise<void>;
    act(() => { select = result.current.selectTask("child"); });
    await act(async () => { await Promise.resolve(); });
    expect(signals).toHaveLength(1);

    // An Activity-only invalidation asks for the record only while the full
    // read is still fetching the Tree. It must not abort that Tree request.
    await act(async () => {
      await result.current.refreshSelected(false);
    });
    expect(signals[0]?.aborted).toBe(false);
    expect(getTask).toHaveBeenCalledTimes(1);
    expect(result.current.selectedTree).toBeNull();

    await act(async () => {
      tree.resolve(treeOf(task));
      await select;
    });
    await vi.waitFor(() => expect(getTask).toHaveBeenCalledTimes(2));

    // The Tree commits, and the deferred detail-only refresh runs afterwards.
    expect(result.current.selectedTree).not.toBeNull();
    expect(getTree).toHaveBeenCalledTimes(1);
    expect(result.current.selectedTask?.id).toBe("child");
  });

  it("defers a detail-only invalidation during a background full read too", async () => {
    const task = makeTaskRecord("task-1");
    const getTask = vi.fn(async () => readOf(task));
    const getTree = vi.fn(
      (
        _root: string,
        _direction?: string,
        _depth?: number,
        _limit?: number,
        _signal?: AbortSignal,
      ): Promise<TaskTreeResponse> => Promise.resolve(treeOf(task)),
    );
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );
    await act(async () => {
      await result.current.selectTask("task-1");
    });

    // The background full read now delays its Tree; a detail-only event follows.
    const tree = deferred<TaskTreeResponse>();
    const signals: (AbortSignal | undefined)[] = [];
    getTree.mockImplementation(
      (
        _root: string,
        _direction?: string,
        _depth?: number,
        _limit?: number,
        signal?: AbortSignal,
      ) => {
        signals.push(signal);
        return tree.promise;
      },
    );
    const getTreeCalls = getTree.mock.calls.length;
    const full = result.current.refreshSelected(true);
    await act(async () => { await Promise.resolve(); });
    expect(signals).toHaveLength(1);

    await act(async () => {
      await result.current.refreshSelected(false);
    });
    expect(signals[0]?.aborted).toBe(false);

    await act(async () => {
      tree.resolve(treeOf(task));
      await full;
    });
    await vi.waitFor(() => expect(getTask).toHaveBeenCalledTimes(3));
    expect(getTree).toHaveBeenCalledTimes(getTreeCalls + 1);
    expect(result.current.selectedTree).not.toBeNull();
  });

  it("retries a Tree read that failed while keeping the previous Tree visible", async () => {
    const task = makeTaskRecord("child", {
      rootTaskId: "root",
      depth: 1,
      task: { title: "child" },
    });
    const initialTree = treeOf(task);
    const refreshedTree = treeOf(makeTaskRecord("child", { task: { title: "child" } }));
    const getTask = vi.fn(async () => readOf(task));
    const getTree = vi
      .fn()
      .mockResolvedValueOnce(initialTree)
      .mockRejectedValueOnce(new Error("Tree read failed"))
      .mockResolvedValueOnce(refreshedTree);
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );
    await act(async () => {
      await result.current.selectTask("child");
    });
    expect(result.current.selectedTree).toBe(initialTree);
    expect(getTree).toHaveBeenCalledTimes(1);

    // A background full refresh reads the record but fails its Tree. The Tree
    // already on screen stays, without being cleared.
    await act(async () => {
      await result.current.refreshSelected(true);
    });
    expect(getTree).toHaveBeenCalledTimes(2);
    expect(result.current.selectedTree).toBe(initialTree);

    // A later detail-only invalidation sees the Tree as unrefreshed and
    // escalates to a full read instead of skipping the request.
    await act(async () => {
      await result.current.refreshSelected(false);
    });
    expect(getTree).toHaveBeenCalledTimes(3);
    expect(result.current.selectedTree).toBe(refreshedTree);
  });

  it("keeps the newest full read when two resolve out of order", async () => {
    const task = makeTaskRecord("task-1");
    const initialTree = treeOf(task);
    const getTask = vi.fn(async () => readOf(task));
    const getTree = vi.fn(async () => initialTree);
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );
    await act(async () => {
      await result.current.selectTask("task-1");
    });

    const older = deferred<TaskReadResponse>();
    const newer = deferred<TaskReadResponse>();
    getTask
      .mockImplementationOnce(() => older.promise)
      .mockImplementationOnce(() => newer.promise);

    let olderDone!: Promise<void>;
    let newerDone!: Promise<void>;
    act(() => { olderDone = result.current.refreshSelected(true); });
    act(() => { newerDone = result.current.refreshSelected(true); });

    await act(async () => {
      newer.resolve(readOf(makeTaskRecord("task-1", { task: { title: "newer" } })));
      await newerDone;
    });
    await act(async () => {
      older.resolve(readOf(makeTaskRecord("task-1", { task: { title: "older" } })));
      await olderDone;
    });

    expect(result.current.selectedTask?.task.title).toBe("newer");
  });

  it("escalates a detail-only refresh when the selected Task has no committed Tree", async () => {
    const task = makeTaskRecord("task-1");
    const getTask = vi.fn(async () => readOf(task));
    // The initial full read cannot produce a Tree, so none is committed.
    const getTree = vi.fn(async (): Promise<TaskTreeResponse> => {
      throw new Error("tree unavailable");
    });
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useTaskDetail({ clientRef, onAuthFailure: vi.fn() }),
    );
    await act(async () => {
      await result.current.selectTask("task-1");
    });
    expect(result.current.selectedTask?.id).toBe("task-1");
    expect(result.current.selectedTree).toBeNull();

    getTree.mockClear();
    getTree.mockResolvedValueOnce(treeOf(task));
    await act(async () => {
      await result.current.refreshSelected(false);
    });

    // A detail-only invalidation must not leave a selection without its Tree.
    expect(getTree).toHaveBeenCalledTimes(1);
    expect(result.current.selectedTree).not.toBeNull();
  });
});

it("keeps the linked task ID retryable after a missing or inaccessible result", async () => {
  const task = makeTaskRecord("linked");
  const getTask = vi.fn(async () => readOf(task));
  const client = detailClient({ getTask, getTaskTree: vi.fn(async () => treeOf(task)) });
  const { result } = renderHook(() => useTaskDetail({ clientRef: { current: client }, onAuthFailure: vi.fn() }));
  await act(() => result.current.selectTask(task.id));
  getTask.mockRejectedValueOnce(new HubApiError(404, "NotFound", "missing"));
  await act(() => result.current.refreshSelected());
  expect(result.current.selectedTask).toBeNull();
  expect(result.current.selectedTree).toBeNull();
  expect(result.current.detailError).toBeTruthy();
  await act(() => result.current.retrySelected());
  expect(getTask).toHaveBeenCalledTimes(3);
  expect(result.current.selectedTask?.id).toBe(task.id);
});

describe("useTaskDetail unchanged refresh identity", () => {
  it("keeps the selected Task and Tree objects when a burst-driven refresh returns identical content", async () => {
    const task = makeTaskRecord("task-1", { status: "running", task: { title: "steady" } });
    const getTask = vi.fn(async () => readOf(structuredClone(task)));
    const getTree = vi.fn(async () => structuredClone(treeOf(task)));
    const client = detailClient({ getTask, getTaskTree: getTree });
    const clientRef = { current: client };
    let renders = 0;
    const { result } = renderHook(() => {
      renders += 1;
      return useTaskDetail({ clientRef, onAuthFailure: vi.fn() });
    });
    await act(async () => { await result.current.selectTask(task.id); });
    const selected = result.current.selectedTask;
    const tree = result.current.selectedTree;
    const settledRenders = renders;

    await act(async () => { await result.current.refreshSelected(false); });
    await act(async () => { await result.current.refreshSelected(true); });
    expect(result.current.selectedTask).toBe(selected);
    expect(result.current.selectedTree).toBe(tree);
    expect(renders - settledRenders).toBeLessThanOrEqual(1);
    expect(getTask).toHaveBeenCalledTimes(3);
    expect(getTree).toHaveBeenCalledTimes(2);
  });
});
