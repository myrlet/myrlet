/**
 * Cancellation-reason hydration: deduplication, bounded concurrency, reuse of
 * an already-read detail, session fencing, and retry after a failed read.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskReadResponse } from "../api/types";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { useCancelReasons } from "./useCancelReasons";

afterEach(cleanup);

function cancelled(
  id: string,
  overrides: Partial<SnapshotTaskSummary> = {},
): SnapshotTaskSummary {
  return makeSnapshot(id, {
    status: "cancelled",
    title: "Nightly retry",
    sourceTaskId: "origin",
    ...overrides,
  });
}

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function readOf(reason: string | null): TaskReadResponse {
  return {
    task: makeTaskRecord("task-read", { cancelReason: reason }),
    related: [],
    relatedTruncated: false,
  };
}

describe("useCancelReasons", () => {
  it("requests each ambiguous Task once and reuses a concurrent read", () => {
    const getTask = vi.fn(() => new Promise<TaskReadResponse>(() => undefined));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };
    const tasks = [cancelled("t1"), cancelled("t2")];

    const { rerender } = renderHook(
      ({ current }: { current: SnapshotTaskSummary[] }) =>
        useCancelReasons(current, clientRef, "connected"),
      { initialProps: { current: tasks } },
    );
    expect(getTask).toHaveBeenCalledTimes(2);
    expect(getTask).toHaveBeenCalledWith("t1");
    expect(getTask).toHaveBeenCalledWith("t2");

    // A new Snapshot array with the same Tasks must not fan out again.
    rerender({ current: [cancelled("t1"), cancelled("t2")] });
    expect(getTask).toHaveBeenCalledTimes(2);
  });

  it("bounds concurrency and starts the next read as one finishes", async () => {
    const pending = new Map<string, Deferred<TaskReadResponse>>();
    const getTask = vi.fn((taskId: string) => {
      const entry = deferred<TaskReadResponse>();
      pending.set(taskId, entry);
      return entry.promise;
    });
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };
    const tasks = Array.from({ length: 10 }, (_value, index) => cancelled(`t${index}`));

    renderHook(() => useCancelReasons(tasks, clientRef, "connected"));
    expect(getTask).toHaveBeenCalledTimes(6);

    await act(async () => {
      pending.get("t0")?.resolve(readOf("first"));
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(7);
  });

  it("reuses the selected Task's already-read detail", () => {
    const getTask = vi.fn(() => new Promise<TaskReadResponse>(() => undefined));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };
    const selected = makeTaskRecord("t1", {
      status: "cancelled",
      cancelReason: "superseded by t9",
    });

    const { result } = renderHook(() =>
      useCancelReasons([cancelled("t1")], clientRef, "connected", selected),
    );

    expect(result.current.get("t1")).toBe("superseded by t9");
    expect(getTask).not.toHaveBeenCalled();
  });

  it("discards a response from a replaced session", async () => {
    const entry = deferred<TaskReadResponse>();
    const first = { getTask: vi.fn(() => entry.promise) } as unknown as HubClient;
    const clientRef: { current: HubClient | null } = { current: first };

    const { result } = renderHook(() =>
      useCancelReasons([cancelled("t1")], clientRef, "connected"),
    );
    clientRef.current = { getTask: vi.fn() } as unknown as HubClient;

    await act(async () => {
      entry.resolve(readOf("stale reason"));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(result.current.get("t1")).toBeUndefined();
  });

  it("retries a failed read on the next invalidation", async () => {
    const getTask = vi
      .fn()
      .mockRejectedValueOnce(new Error("temporarily unavailable"))
      .mockResolvedValueOnce(readOf("recovered"));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };
    const tasks = [cancelled("t1")];

    const { result, rerender } = renderHook(
      ({ current }: { current: SnapshotTaskSummary[] }) =>
        useCancelReasons(current, clientRef, "connected"),
      { initialProps: { current: tasks } },
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(1);

    // A new Snapshot array is an invalidation; the unloaded Task is retried.
    rerender({ current: [cancelled("t1")] });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(2);
    expect(result.current.get("t1")).toBe("recovered");
  });
});

describe("useCancelReasons negative caching", () => {
  it.each([
    ["null", null],
    ["empty", ""],
  ])("caches a successful %s reason as loaded", async (_label, reason) => {
    const getTask = vi.fn().mockResolvedValue(readOf(reason));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };

    const { result, rerender } = renderHook(
      ({ current }: { current: SnapshotTaskSummary[] }) =>
        useCancelReasons(current, clientRef, "connected"),
      { initialProps: { current: [cancelled("t1")] } },
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(1);
    expect(result.current.get("t1")).toBeUndefined();

    // Negative results are final: repeated Snapshot updates do not re-fetch.
    rerender({ current: [cancelled("t1")] });
    rerender({ current: [cancelled("t1")] });
    await act(async () => {
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(1);
  });

  it("still hydrates a non-empty reason on the first successful read", async () => {
    const getTask = vi.fn().mockResolvedValue(readOf("superseded by a retry"));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };

    const { result } = renderHook(() =>
      useCancelReasons([cancelled("t1")], clientRef, "connected"),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(result.current.get("t1")).toBe("superseded by a retry");
  });

  it("reuses a selected detail even when it carries no reason", () => {
    const getTask = vi.fn(() => new Promise<TaskReadResponse>(() => undefined));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };
    const selected = makeTaskRecord("t1", {
      status: "cancelled",
      cancelReason: null,
    });

    renderHook(() =>
      useCancelReasons([cancelled("t1")], clientRef, "connected", selected),
    );
    expect(getTask).not.toHaveBeenCalled();
  });
});

describe("useCancelReasons cancellation-answer invalidation", () => {
  it("re-reads a Task whose answer arrives after an empty reason was cached", async () => {
    const getTask = vi
      .fn()
      .mockResolvedValueOnce(readOf(null))
      .mockResolvedValueOnce(readOf("Harness confirmed the cancellation"));
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };

    const { result, rerender } = renderHook(
      ({ current }: { current: SnapshotTaskSummary[] }) =>
        useCancelReasons(current, clientRef, "connected"),
      { initialProps: { current: [cancelled("t1")] } },
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(1);
    expect(result.current.get("t1")).toBeUndefined();

    // `task.cancel_reported` refreshes the Snapshot; the Task's cancellation
    // answer changes even though its ID and ambiguity do not.
    rerender({ current: [cancelled("t1", { cancelState: "confirmed" })] });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(2);
    expect(result.current.get("t1")).toBe("Harness confirmed the cancellation");
  });

  it("invalidates only a negative result whose answer changed", async () => {
    const getTask = vi.fn((taskId: string) =>
      Promise.resolve(readOf(taskId === "t1" ? "already known" : null)),
    );
    const client = { getTask } as unknown as HubClient;
    const clientRef = { current: client };

    const { rerender } = renderHook(
      ({ current }: { current: SnapshotTaskSummary[] }) =>
        useCancelReasons(current, clientRef, "connected"),
      {
        initialProps: {
          current: [cancelled("t1"), cancelled("t2"), cancelled("t3")],
        },
      },
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getTask).toHaveBeenCalledTimes(3);
    getTask.mockClear();

    rerender({
      current: [
        // Positive cache: its answer changed but the reason is already known.
        cancelled("t1", { cancelState: "confirmed" }),
        // Negative cache: its answer changed, so it must be read again.
        cancelled("t2", { cancelState: "confirmed" }),
        // Unrelated Task: neither its answer nor its cache changed.
        cancelled("t3"),
      ],
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(getTask.mock.calls.map(([taskId]) => taskId)).toEqual(["t2"]);
  });
});
