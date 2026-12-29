/**
 * Activity cache scoping.
 *
 * The cache exists only to survive Inspector subtree remounts within one Hub
 * session. A range read on a previous session client must never be shown after
 * the session is replaced, even when a Task ID is reused.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { StrictMode, useLayoutEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { ActivityItem, TaskActivityResponse } from "../api/types";
import { deferred } from "../test/fixtures";
import { ActivityUiCacheProvider } from "./ActivityUiCacheContext";
import { useActivityAutoRead } from "./useActivityAutoRead";
import { useTaskActivity } from "./useTaskActivity";

afterEach(cleanup);

function item(seq: number): ActivityItem {
  return {
    seq,
    kind: "message",
    data: { role: "assistant", status: "completed", text: `message ${seq}` },
  };
}

function messageItem(seq: number, text: string): ActivityItem {
  return {
    seq,
    kind: "message",
    data: { role: "assistant", status: "completed", text },
  };
}

function toolItem(
  seq: number,
  name: string,
  status: "running" | "completed" | "incomplete",
  output: string | null = null,
): ActivityItem {
  return {
    seq,
    kind: "toolCall",
    data: { status, name, output },
  };
}

function statusOf(entry: ActivityItem): string | null {
  const data = entry.data;
  return "status" in data ? data.status : null;
}

function outputOf(entry: ActivityItem): string | null {
  if (entry.kind === "toolCall") {
    return entry.data.output ?? null;
  }
  return null;
}

function textOf(entry: ActivityItem): string | null {
  if (entry.kind === "message") {
    return entry.data.text;
  }
  return null;
}

/**
 * A Hub session fake exposing only the read `useTaskActivity` performs.
 * The parameter type type-checks each fake against the real `HubClient`
 * signature; `HubClient`'s private request plumbing rules out a structural
 * object, so the verified fake is widened once here.
 */
function activityClient(reads: Pick<HubClient, "getTaskActivity">): HubClient {
  return reads as HubClient;
}

function fakeClient(items: ActivityItem[]): HubClient {
  const page: TaskActivityResponse = { taskId: "t1", items, nextSeq: null, truncated: false };
  return activityClient({ getTaskActivity: vi.fn(async () => page) });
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
  const client = activityClient({
    getTaskActivity: vi.fn(async () => activityPage(items, null)),
  });
  return client;
}

const SIGNAL = expect.any(AbortSignal);

describe("useTaskActivity paging", () => {
  it("loads the timeline when StrictMode cancels the initial refresh", async () => {
    const getTaskActivity: HubClient["getTaskActivity"] = async (_id, _after, _limit, signal) => {
      await Promise.resolve();
      signal?.throwIfAborted();
      return activityPage([item(1)]);
    };
    const clientRef = { current: activityClient({ getTaskActivity }) };
    const { result } = renderHook(() => {
      const state = useTaskActivity({ taskId: "t1", clientRef });
      useActivityAutoRead(state, { taskId: "t1", active: true, activityCount: 1, hint: null });
      return state;
    }, { wrapper: StrictMode });
    await act(async () => {});
    expect(result.current.items).toEqual([item(1)]);
  });

  it("reconciles the loaded range on reconnect even after a failed continuation", async () => {
    const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>()
      .mockResolvedValueOnce(activityPage([toolItem(1, "Read", "running")], 1))
      .mockRejectedValueOnce(new Error("offline"))
      .mockImplementation(async (_, after) => after === null
        ? activityPage([toolItem(1, "Read", "completed", "done")], 1)
        : activityPage([item(2)]));
    const clientRef = { current: activityClient({ getTaskActivity }) };
    const { result, rerender } = renderHook((revision: number) => {
      const state = useTaskActivity({ taskId: "t1", clientRef });
      useActivityAutoRead(state, { taskId: "t1", active: true, activityCount: 2, hint: { taskId: null, revision } });
      return state;
    }, { initialProps: 0 });
    await act(async () => {});
    await act(() => result.current.loadMore());
    expect(result.current.error).toBe("offline");
    await act(async () => rerender(1));
    expect(outputOf(result.current.items[0])).toBe("done");
    expect(result.current.error).toBeNull();
    await act(() => result.current.loadMore());
    expect(getTaskActivity.mock.calls.map(call => call[1])).toEqual([null, 1, null, 1]);
  });

  it("reads the first page from after=null and exposes pagination", async () => {
    const client = pagingClient([messageItem(0, "p")]);
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(client.getTaskActivity).toHaveBeenCalledWith("t1", null, 200, SIGNAL);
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
            messageItem(0, "p"),
            messageItem(1, "a"),
          ],
          2,
        ),
      )
      .mockResolvedValueOnce(
        activityPage(
          [
            messageItem(1, "a"),
            toolItem(2, "Read", "completed"),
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

    expect(client.getTaskActivity).toHaveBeenLastCalledWith("t1", 2, 200, SIGNAL);
    expect(result.current.items.map((entry) => entry.seq)).toEqual([0, 1, 2]);
    expect(statusOf(result.current.items.find((entry) => entry.seq === 2)!)).toBe("completed");
    expect(result.current.hasMore).toBe(false);
  });

  it("re-reads the loaded range so a same-seq completion is corrected", async () => {
    const client = pagingClient();
    client.getTaskActivity = vi
      .fn()
      .mockResolvedValueOnce(
        activityPage([
          messageItem(0, "p"),
          toolItem(1, "Bash", "running"),
        ]),
      )
      .mockResolvedValueOnce(
        activityPage([
          messageItem(0, "p"),
          toolItem(1, "Bash", "completed", "ok"),
        ]),
      );
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(statusOf(result.current.items[1])).toBe("running");

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items).toHaveLength(2);
    expect(result.current.items[1].seq).toBe(1);
    expect(statusOf(result.current.items[1])).toBe("completed");
    expect(outputOf(result.current.items[1])).toBe("ok");
  });

  it("does not fetch past a partially loaded range ending on the page boundary", async () => {
    const all = Array.from({ length: 450 }, (_value, seq) =>
      messageItem(seq, `item ${seq}`),
    );
    const client = pagingClient();
    const getActivity = vi.fn(async (_taskId: string, after?: number | null) => {
      const slice = all.filter((entry) => entry.seq > (after ?? -1)).slice(0, 200);
      const last = slice[slice.length - 1];
      const next = last !== undefined && last.seq < 449 ? last.seq : null;
      return activityPage(slice, next);
    });
    client.getTaskActivity = getActivity;
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items).toHaveLength(200);
    expect(result.current.hasMore).toBe(true);
    getActivity.mockClear();

    await act(async () => {
      await result.current.retry();
    });
    expect(getActivity.mock.calls).toEqual([["t1", null, 200, SIGNAL]]);
    expect(result.current.items).toHaveLength(200);

    getActivity.mockClear();
    await act(async () => {
      await result.current.loadMore();
    });
    expect(getActivity.mock.calls).toEqual([["t1", 199, 200, SIGNAL]]);
    expect(result.current.items.map((entry) => entry.seq)).toEqual(
      all.slice(0, 400).map(({ seq }) => seq),
    );
  });

  it("follows short pages across gaps and sees late arrivals and corrections", async () => {
    const client = pagingClient();
    const get = vi.fn()
      .mockResolvedValueOnce(activityPage([messageItem(2, "start"), toolItem(50, "build", "running")], 50))
      .mockResolvedValueOnce(activityPage([messageItem(2, "start")], 2))
      .mockResolvedValueOnce(activityPage([messageItem(7, "late")], 7))
      .mockResolvedValueOnce(activityPage([messageItem(19, "late")], 19))
      .mockResolvedValueOnce(activityPage([toolItem(50, "build", "completed"), messageItem(90, "more")]))
      .mockResolvedValueOnce(activityPage([messageItem(90, "more")]));
    client.getTaskActivity = get;
    const clientRef = { current: client };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));
    await act(async () => result.current.retry());
    await act(async () => result.current.retry());
    expect(get.mock.calls.map((call) => call[1])).toEqual([null, null, 2, 7, 19]);
    expect(result.current.items.map((item) => item.seq)).toEqual([2, 7, 19, 50]);
    expect(statusOf(result.current.items[3])).toBe("completed");
    expect(result.current.hasMore).toBe(true);
    await act(async () => result.current.loadMore());
    expect(get).toHaveBeenLastCalledWith("t1", 50, 200, SIGNAL);
    expect(result.current.items.at(-1)?.seq).toBe(90);
    expect(result.current.hasMore).toBe(false);
  });

  it("reports a read failure, keeps the last items, and retries the same read", async () => {
    const client = pagingClient();
    client.getTaskActivity = vi
      .fn()
      .mockResolvedValueOnce(activityPage([messageItem(0, "p")]))
      .mockRejectedValueOnce(new HubApiError(503, "Unavailable", "The Hub is restarting."))
      .mockResolvedValueOnce(activityPage([messageItem(0, "p")]));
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
    expect(client.getTaskActivity).toHaveBeenLastCalledWith("t1", null, 200, SIGNAL);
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
      resolve(activityPage([messageItem(0, "stale")]));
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
            settle(activityPage([messageItem(0, "new")]));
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
    expect(textOf(result.current.items[0])).toBe("new");

    await act(async () => {
      resolve(activityPage([messageItem(0, "late t1")]));
      await read;
    });
    expect(textOf(result.current.items[0])).toBe("new");
  });
});

it("does not page a previous Task range during a pre-reset selection callback", async () => {
  const client = pagingClient([messageItem(1, "old")]);
  const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>(async () =>
    activityPage([messageItem(1, "old")], 1),
  );
  client.getTaskActivity = getTaskActivity;
  const clientRef = { current: client };
  const view = renderHook(
    ({ taskId }: { taskId: string }) => {
      const state = useTaskActivity({ taskId, clientRef });
      useLayoutEffect(() => {
        if (taskId === "t2") void state.loadMore();
      }, [state.loadMore, taskId]);
      return state;
    },
    { initialProps: { taskId: "t1" } },
  );

  await act(async () => {
    await view.result.current.retry();
  });
  expect(view.result.current.items.map((entry) => entry.seq)).toEqual([1]);
  getTaskActivity.mockClear();

  view.rerender({ taskId: "t2" });
  expect(getTaskActivity).not.toHaveBeenCalled();
  expect(view.result.current.items).toEqual([]);
});

it("batches history reads without losing a late item, a correction or the partial cursor", async () => {
  const rows = Array.from({ length: 1400 }, (_, i) => item(2 * i));
  const get = vi.fn<HubClient["getTaskActivity"]>(async (_, after, limit) => {
    const page = rows.filter(row => row.seq > (after ?? -1)).slice(0, limit);
    return activityPage(structuredClone(page), page.at(-1)!.seq);
  });
  const clientRef = { current: activityClient({ getTaskActivity: get }) };
  const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));
  await act(() => result.current.retry());
  for (let i = 1; i < 6; i++) await act(() => result.current.loadMore());
  const old = result.current.items;
  rows[1001] = messageItem(2002, "corrected");
  rows.splice(1, 0, item(1));
  get.mockClear();
  await act(() => result.current.retry());
  expect(get.mock.calls.map(([, after, limit]) => [after, limit])).toEqual([[null, 1000], [1996, 200], [2396, 200]]);
  expect(result.current.items).toHaveLength(1201);
  expect(result.current.items[1].seq).toBe(1);
  expect(result.current.items[2]).toBe(old[1]);
  expect(result.current.items[1002]).toEqual(messageItem(2002, "corrected"));
  expect(result.current.items.at(-1)).toBe(old.at(-1));
  await act(() => result.current.loadMore());
  expect(get).toHaveBeenLastCalledWith("t1", 2398, 200, SIGNAL);
});

it("ignores a queued load-more callback after closing the reader", async () => {
  const getTaskActivity = vi.fn(async () => activityPage([item(0)], 0));
  const clientRef = { current: activityClient({ getTaskActivity }) };
  const { result, unmount } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }));
  await act(() => result.current.retry());
  const queued = result.current.loadMore;
  unmount();
  await queued();
  expect(getTaskActivity).toHaveBeenCalledOnce();
});

describe("useTaskActivity burst refresh discipline", () => {
  it("keeps the state and row identities and stays silent when a refresh returns the same range", async () => {
    const page = activityPage([messageItem(0, "p"), toolItem(1, "Bash", "completed", "ok")]);
    const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>(async () => structuredClone(page));
    const clientRef = { current: activityClient({ getTaskActivity }) };
    let renders = 0;
    const { result } = renderHook(() => {
      renders += 1;
      return useTaskActivity({ taskId: "t1", clientRef });
    }, { wrapper: ActivityUiCacheProvider });
    await act(async () => { await result.current.retry(); });
    const before = result.current;
    const beforeItems = result.current.items;
    const rendersAfterFirstRead = renders;

    await act(async () => { await result.current.retry("refresh"); });
    // One re-render for the state check is allowed; the returned state keeps its identity.
    expect(result.current).toBe(before);
    expect(result.current.items).toBe(beforeItems);
    expect(result.current.loading).toBe(false);
    expect(renders - rendersAfterFirstRead).toBeLessThanOrEqual(1);
    expect(getTaskActivity).toHaveBeenCalledTimes(2);
  });

  it("coalesces refresh hints that arrive while a refresh is already in flight", async () => {
    const first = deferred<TaskActivityResponse>();
    const second = deferred<TaskActivityResponse>();
    const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>()
      .mockResolvedValueOnce(activityPage([messageItem(0, "p")]))
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const clientRef = { current: activityClient({ getTaskActivity }) };
    const { result } = renderHook(() => useTaskActivity({ taskId: "t1", clientRef }), { wrapper: ActivityUiCacheProvider });
    await act(async () => { await result.current.retry(); });

    let inFlight!: Promise<void>;
    const trailing: Promise<void>[] = [];
    act(() => { inFlight = result.current.retry("refresh"); });
    act(() => { trailing.push(result.current.retry("refresh"), result.current.retry("refresh")); });
    expect(getTaskActivity).toHaveBeenCalledTimes(2);
    expect(getTaskActivity.mock.calls[1][3]?.aborted).toBe(false);

    await act(async () => {
      first.resolve(activityPage([messageItem(0, "p")]));
      await inFlight;
    });
    // One trailing read covers the whole burst and commits the late row.
    expect(getTaskActivity).toHaveBeenCalledTimes(3);
    await act(async () => {
      second.resolve(activityPage([messageItem(0, "p"), messageItem(2, "late")]));
      await Promise.all(trailing);
    });
    expect(result.current.items.map((entry) => entry.seq)).toEqual([0, 2]);
  });
});
