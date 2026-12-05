/**
 * Activity cache scoping.
 *
 * The cache exists only to survive Inspector subtree remounts within one Hub
 * session. A range read on a previous session client must never be shown after
 * the session is replaced, even when a Task ID is reused.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { ActivityItem, TaskActivityResponse } from "../api/types";
import { useTaskActivity } from "./useTaskActivity";

afterEach(cleanup);

function item(seq: number): ActivityItem {
  return {
    seq,
    kind: "message",
    data: { role: "assistant", status: "completed", text: `message ${seq}` },
  };
}

function fakeClient(items: ActivityItem[]): HubClient {
  const page: TaskActivityResponse = { taskId: "t1", items, truncated: false };
  return {
    getTaskActivity: vi.fn(async () => page),
  } as unknown as HubClient;
}

describe("useTaskActivity cache session bound", () => {
  it("never exposes a range read on a replaced session client", async () => {
    const first = fakeClient([item(1)]);
    const clientRef: { current: HubClient | null } = { current: first };
    const { result, rerender } = renderHook(() =>
      useTaskActivity({ taskId: "t1", clientRef }),
    );

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items.map((entry) => entry.seq)).toEqual([1]);

    // A new session gets a new client instance; the cached range belongs to the
    // old one and must not be rendered for the first paint of the new session.
    clientRef.current = fakeClient([item(2)]);
    rerender();
    expect(result.current.items).toEqual([]);
  });
});

/* --------------------------------------------------------------------- */
/* Activity paging (recovered from the parked suite)                      */
/* --------------------------------------------------------------------- */

function activityPage(
  items: TaskActivityResponse["items"],
  nextSeq: number | null = null,
): TaskActivityResponse {
  return { taskId: "t1", items, nextSeq, truncated: nextSeq !== null };
}

function pagingClient(items: ActivityItem[] = [item(1)]) {
  const client = {
    getTaskActivity: vi.fn(async () => activityPage(items, null)),
  } as unknown as HubClient;
  return client;
}

const SIGNAL = expect.any(AbortSignal);

describe("useTaskActivity paging", () => {
  it("reads the first page from after=null and exposes pagination", async () => {
    const client = pagingClient([{ seq: 0, kind: "message", text: "p" }]);
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(client.getTaskActivity).toHaveBeenCalledWith("t1", null, 100, SIGNAL);
    expect(result.current.items).toHaveLength(1);
    expect(result.current.error).toBeNull();
  });

  it("appends a later page by seq and never duplicates an upserted item", async () => {
    const client = pagingClient();
    client.getTaskActivity = vi
      .fn()
      .mockResolvedValueOnce(
        activityPage(
          [
            { seq: 0, kind: "message", text: "p" },
            { seq: 1, kind: "message", text: "a" },
          ],
          2,
        ),
      )
      .mockResolvedValueOnce(
        activityPage(
          [
            { seq: 1, kind: "message", text: "a" },
            { seq: 2, kind: "toolCall", name: "Read", status: "completed" },
          ],
          null,
        ),
      );
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    await act(async () => {
      await result.current.loadMore();
    });

    expect(client.getTaskActivity).toHaveBeenLastCalledWith("t1", 2, 100, SIGNAL);
    expect(result.current.items.map((entry) => entry.seq)).toEqual([0, 1, 2]);
    expect(result.current.items.find((entry) => entry.seq === 2)?.status).toBe("completed");
    expect(result.current.hasMore).toBe(false);
  });

  it("re-reads the loaded range so a same-seq completion is corrected", async () => {
    const client = pagingClient();
    client.getTaskActivity = vi
      .fn()
      .mockResolvedValueOnce(
        activityPage([
          { seq: 0, kind: "message", text: "p" },
          { seq: 1, kind: "toolCall", name: "Bash", status: "running" },
        ]),
      )
      .mockResolvedValueOnce(
        activityPage([
          { seq: 0, kind: "message", text: "p" },
          { seq: 1, kind: "toolCall", name: "Bash", output: "ok", status: "completed" },
        ]),
      );
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items[1].status).toBe("running");

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items).toHaveLength(2);
    expect(result.current.items[1]).toMatchObject({ seq: 1, status: "completed", output: "ok" });
  });

  it("does not fetch past a partially loaded range ending on the page boundary", async () => {
    const all = Array.from({ length: 250 }, (_value, seq) => ({
      seq,
      kind: "message" as const,
      text: `item ${seq}`,
    }));
    const client = pagingClient();
    const getActivity = vi.fn(async (_taskId: string, after?: number | null) => {
      const slice = all.filter((entry) => entry.seq > (after ?? -1)).slice(0, 100);
      const last = slice[slice.length - 1];
      const next = last !== undefined && last.seq < 249 ? last.seq : null;
      return activityPage(slice, next);
    });
    client.getTaskActivity = getActivity;
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items).toHaveLength(100);
    expect(result.current.hasMore).toBe(true);
    getActivity.mockClear();

    await act(async () => {
      await result.current.retry();
    });
    expect(getActivity.mock.calls).toEqual([["t1", null, 100, SIGNAL]]);
    expect(result.current.items).toHaveLength(100);

    getActivity.mockClear();
    await act(async () => {
      await result.current.loadMore();
    });
    expect(getActivity.mock.calls).toEqual([["t1", 99, 100, SIGNAL]]);
    expect(result.current.items.map((entry) => entry.seq)).toEqual(
      all.slice(0, 200).map(({ seq }) => seq),
    );
  });

  it("reports a read failure, keeps the last items, and retries the same read", async () => {
    const client = pagingClient();
    client.getTaskActivity = vi
      .fn()
      .mockResolvedValueOnce(activityPage([{ seq: 0, kind: "message", text: "p" }]))
      .mockRejectedValueOnce(new HubApiError(503, "Unavailable", "The Hub is restarting."))
      .mockResolvedValueOnce(activityPage([{ seq: 0, kind: "message", text: "p" }]));
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.error).toBe("The Hub is restarting.");
    expect(result.current.items).toHaveLength(1);

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.error).toBeNull();
    expect(client.getTaskActivity).toHaveBeenCalledTimes(3);
    expect(client.getTaskActivity).toHaveBeenLastCalledWith("t1", null, 100, SIGNAL);
  });

  it("drops a page that resolves after the Hub session is replaced", async () => {
    let resolve!: (value: TaskActivityResponse) => void;
    const client = pagingClient();
    client.getTaskActivity = vi.fn(
      () => new Promise<TaskActivityResponse>((settle) => { resolve = settle; }),
    );
    const clientRef: { current: HubClient | null } = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    let read!: Promise<void>;
    act(() => { read = result.current.retry(); });
    clientRef.current = pagingClient();
    await act(async () => {
      resolve(activityPage([{ seq: 0, kind: "message", text: "stale" }]));
      await read;
    });
    expect(result.current.items).toHaveLength(0);
  });

  it("drops a page that resolves after the selection changed", async () => {
    const client = pagingClient();
    let resolve!: (value: TaskActivityResponse) => void;
    client.getTaskActivity = vi.fn(
      (taskId: string) =>
        new Promise<TaskActivityResponse>((settle) => {
          if (taskId === "t1") {
            resolve = settle;
          } else {
            settle(activityPage([{ seq: 0, kind: "message", text: "new" }]));
          }
        }),
    );
    const clientRef = { current: client };
    const { result, rerender } = renderHook(
      ({ taskId }: { taskId: string }) => useTaskActivity({ taskId, clientRef }),
      { initialProps: { taskId: "t1" } },
    );

    let read!: Promise<void>;
    act(() => { read = result.current.retry(); });
    rerender({ taskId: "t2" });
    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items[0]?.text).toBe("new");

    await act(async () => {
      resolve(activityPage([{ seq: 0, kind: "message", text: "late t1" }]));
      await read;
    });
    expect(result.current.items[0]?.text).toBe("new");
  });
});
