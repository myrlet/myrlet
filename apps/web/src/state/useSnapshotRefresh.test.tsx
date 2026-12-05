/**
 * Refresh intent coalescing and retry scope.
 *
 * A missing pending intent is neutral. Merging it must not turn a `none` or
 * `detail` invalidation into a full selected read, and a failed detail-only
 * refresh must retry detail-only rather than escalating to the Tree.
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

function snapshot(eventCursor: number): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: eventCursor,
    eventCursor,
    tasksTruncated: false,
    totalTasks: 0,
    workers: [],
    tasks: [],
  };
}

function setup() {
  const reads: Deferred<GlobalSnapshot>[] = [];
  const client = {
    getSnapshot: vi.fn(() => {
      const read = deferred<GlobalSnapshot>();
      reads.push(read);
      return read.promise;
    }),
  } as unknown as HubClient;
  const clientRef = { current: client as HubClient | null };
  const streamOpenRef = { current: true };
  const failSession = vi.fn();
  const refreshSelected = vi.fn(async (_includeTree?: boolean) => undefined);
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

  return { ...hook, reads, refreshSelected, loadSettings, applySnapshot };
}

async function nextRead(reads: Deferred<GlobalSnapshot>[], count: number): Promise<void> {
  await vi.waitFor(() => expect(reads).toHaveLength(count));
}

describe("useSnapshotRefresh intent merging", () => {
  it("keeps a none request neutral when no intent is pending", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "full" });
    });
    act(() => {
      void result.current.refreshAll({ selected: "none" });
    });

    await act(async () => {
      reads[0].resolve(snapshot(1));
    });
    await nextRead(reads, 2);
    await act(async () => {
      reads[1].resolve(snapshot(2));
      await first;
    });

    // The in-flight full read committed once; the trailing neutral read must
    // not escalate into a second full selected read.
    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(true);
  });

  it("merges none + none without a selected read", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "none" });
    });
    act(() => {
      void result.current.refreshAll({ selected: "none" });
    });

    await act(async () => {
      reads[0].resolve(snapshot(1));
    });
    await nextRead(reads, 2);
    await act(async () => {
      reads[1].resolve(snapshot(2));
      await first;
    });

    expect(refreshSelected).not.toHaveBeenCalled();
  });

  it("keeps detail + none at detail scope", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "detail" });
    });
    act(() => {
      void result.current.refreshAll({ selected: "none" });
    });

    await act(async () => {
      reads[0].resolve(snapshot(1));
    });
    await nextRead(reads, 2);
    await act(async () => {
      reads[1].resolve(snapshot(2));
      await first;
    });

    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(false);
  });

  it("widens detail + full to a full selected read", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "detail" });
    });
    act(() => {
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

    expect(refreshSelected.mock.calls.map(([includeTree]) => includeTree)).toEqual([
      false,
      true,
    ]);
  });

  it("merges several invalidations arriving during one in-flight read", async () => {
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "none" });
    });
    act(() => {
      void result.current.refreshAll({ selected: "detail" });
      void result.current.refreshAll({ selected: "none" });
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

    // The first neutral read does not touch the selection; the merged trailing
    // intent is exactly one full read.
    expect(refreshSelected).toHaveBeenCalledTimes(1);
    expect(refreshSelected).toHaveBeenCalledWith(true);
  });

  it("retries a failed detail-only refresh at detail scope", async () => {
    vi.useFakeTimers();
    const { result, reads, refreshSelected } = setup();

    let first!: Promise<void>;
    act(() => {
      first = result.current.refreshAll({ selected: "detail" });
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
    expect(refreshSelected).toHaveBeenCalledWith(false);
  });
});
