/**
 * Refresh intent coalescing, direct detail/settings reads, and retry scope.
 *
 * A missing pending intent is neutral. Merging it must not turn a `none` or
 * `detail` invalidation into a full selected read, and a detail-only request
 * must not pay for a Snapshot read. Only a failed Snapshot read owns the retry
 * timer.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot } from "../api/types";
import { useSnapshotRefresh } from "./useSnapshotRefresh";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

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

function snapshot(generatedAtMs: number): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs,
    tasksTruncated: false,
    totalTasks: 0,
    workers: [],
    tasks: [],
  };
}

interface PendingSelected {
  readonly includeTree: boolean | undefined;
  readonly resolve: () => void;
}

interface SetupOptions {
  /** Hold each `refreshSelected` call until the test resolves it. */
  readonly holdSelected?: boolean;
}

function setup({ holdSelected = false }: SetupOptions = {}) {
  const reads: Deferred<GlobalSnapshot>[] = [];
  const getSnapshot = vi.fn(() => {
    const read = deferred<GlobalSnapshot>();
    reads.push(read);
    return read.promise;
  });
  const client = { getSnapshot } as unknown as HubClient;
  const clientRef = { current: client as HubClient | null };
  const streamOpenRef = { current: true };
  const failSession = vi.fn();
  const pendingSelected: PendingSelected[] = [];
  const refreshSelected = vi.fn((includeTree?: boolean): Promise<void> => {
    if (!holdSelected) {
      return Promise.resolve();
    }
    return new Promise<void>((resolve) => {
      pendingSelected.push({ includeTree, resolve });
    });
  });
  const applySnapshot = vi.fn();
  const loadSettings = vi.fn(async () => undefined);
  const setConnection = vi.fn();

  const hook = renderHook(() =>
    useSnapshotRefresh({
      clientRef,
      streamOpenRef,
      failSession,
      refreshSelected,
      applySnapshot,
      loadSettings,
      setConnection,
    }),
  );

  return {
    ...hook,
    reads,
    getSnapshot,
    refreshSelected,
    pendingSelected,
    loadSettings,
    applySnapshot,
  };
}

async function nextRead(reads: Deferred<GlobalSnapshot>[], count: number): Promise<void> {
  await vi.waitFor(() => expect(reads).toHaveLength(count));
}

/** Flush the microtasks a held `refreshSelected` call yields to. */
async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("useSnapshotRefresh direct reads", () => {
  it("does not read the Snapshot for a detail-only refresh", async () => {
    const { result, getSnapshot, refreshSelected } = setup();

    await act(async () => {
      await result.current.refreshAll({ selected: "detail" });
    });

    expect(getSnapshot).not.toHaveBeenCalled();
    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(false);
  });

  it("loads only the Security & Trust settings for a settings-only refresh", async () => {
    const { result, getSnapshot, loadSettings } = setup();

    await act(async () => {
      await result.current.refreshAll({ selected: "none", settings: true });
    });

    expect(getSnapshot).not.toHaveBeenCalled();
    expect(loadSettings).toHaveBeenCalledTimes(1);
  });

  it("still reads the Snapshot and the full selection for a full refresh", async () => {
    const { result, reads, getSnapshot, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "full" });
    });
    await nextRead(reads, 1);
    await act(async () => {
      reads[0].resolve(snapshot(1));
      await first;
    });

    expect(getSnapshot).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(true);
  });
});

describe("useSnapshotRefresh intent merging", () => {
  it("treats a none request as neutral when no intent is pending", async () => {
    const { result, getSnapshot, refreshSelected } = setup();

    await act(async () => {
      await result.current.refreshAll({ selected: "none" });
    });

    expect(getSnapshot).not.toHaveBeenCalled();
    expect(refreshSelected).not.toHaveBeenCalled();
  });

  it("merges none + none without a read", async () => {
    const { result, getSnapshot, refreshSelected } = setup();

    await act(async () => {
      await result.current.refreshAll({ selected: "none" });
      await result.current.refreshAll({ selected: "none" });
    });

    expect(getSnapshot).not.toHaveBeenCalled();
    expect(refreshSelected).not.toHaveBeenCalled();
  });

  it("keeps detail + Snapshot-only news at both scopes", async () => {
    const { result, reads, getSnapshot, refreshSelected, pendingSelected } = setup({
      holdSelected: true,
    });

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "detail" });
    });
    await flush();
    expect(pendingSelected).toHaveLength(1);
    expect(getSnapshot).not.toHaveBeenCalled();

    act(() => {
      void result.current.refreshAll({ selected: "none", snapshot: true });
    });
    await act(async () => {
      pendingSelected[0].resolve();
    });
    await nextRead(reads, 1);
    await act(async () => {
      reads[0].resolve(snapshot(1));
      await first;
    });

    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(false);
    // Worker/space news in the same window still gets its Snapshot read.
    expect(getSnapshot).toHaveBeenCalledTimes(1);
  });

  it("widens detail + full to a full selected read", async () => {
    const { result, reads, refreshSelected, pendingSelected } = setup({
      holdSelected: true,
    });

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "detail" });
    });
    await flush();
    expect(pendingSelected).toHaveLength(1);

    act(() => {
      void result.current.refreshAll({ selected: "full" });
    });
    await act(async () => {
      pendingSelected[0].resolve();
    });
    await nextRead(reads, 1);
    await act(async () => {
      reads[0].resolve(snapshot(1));
    });
    await flush();
    expect(pendingSelected).toHaveLength(2);

    await act(async () => {
      pendingSelected[1].resolve();
      await first;
    });

    expect(refreshSelected.mock.calls.map(([includeTree]) => includeTree)).toEqual([
      false,
      true,
    ]);
  });

  it("merges several invalidations arriving during one in-flight read", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "none", snapshot: true });
    });
    act(() => {
      void result.current.refreshAll({ selected: "detail" });
      void result.current.refreshAll({ selected: "none", snapshot: true });
      void result.current.refreshAll({ selected: "full" });
    });

    await act(async () => {
      reads[0].resolve(snapshot(1));
    });
    await nextRead(reads, 2);
    await act(async () => {
      reads[1].resolve(snapshot(2));
      await first;
    });

    // The first Snapshot-only read does not touch the selection; the merged
    // trailing intent is exactly one full read.
    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(true);
  });

  it("keeps a failed full refresh when a narrower hint arrives during backoff", async () => {
    vi.useFakeTimers();
    const { result, reads, refreshSelected, loadSettings } = setup();
    await act(async () => {
      const first = result.current.refreshAll({ settings: true });
      reads[0].reject(new HubApiError(503, "Unavailable", "restarting"));
      await first;
      const second = result.current.refreshAll({ selected: "none", snapshot: true });
      reads[1].resolve(snapshot(2));
      await second;
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(reads).toHaveLength(2);
    expect(refreshSelected).toHaveBeenCalledWith(true);
    expect(loadSettings).toHaveBeenCalledTimes(1);
  });

  it("retries a failed Snapshot refresh at its original full scope", async () => {
    vi.useFakeTimers();
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "full" });
    });
    await act(async () => {
      reads[0].reject(new HubApiError(503, "Unavailable", "restarting"));
      await first;
    });
    expect(refreshSelected).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(reads).toHaveLength(2);
    await act(async () => {
      reads[1].resolve(snapshot(1));
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(true);
  });
});
