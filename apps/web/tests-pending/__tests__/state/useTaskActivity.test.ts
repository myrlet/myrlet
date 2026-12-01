/**
 * Activity paging hook: it reads one page for the selected Task, merges a later
 * page by `seq`, fences late pages across selection/session changes, and surfaces
 * a read failure without inventing items.
 *
 * The regressions here are the ones a live Harness exercises: an item corrected
 * in place at the same `seq` (with no `activityCount` change) is picked up even
 * beyond the first page, a reconnect re-reads the loaded range, and a failed
 * read never repeats a write because Activity reads have no side effect.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import type { RefObject } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError, HubClient } from "../../api/client";
import type { ActivityItem, TaskActivityResponse } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead, useTaskActivity } from "../../state/useTaskActivity";

function page(
  items: TaskActivityResponse["items"],
  nextSeq: number | null = null,
): TaskActivityResponse {
  return { taskId: "t1", items, nextSeq, truncated: nextSeq !== null };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function setup(taskId: string | null = "t1") {
  const client = new HubClient({ baseUrl: "", token: "{{SECRET_activity-test}}" });
  const clientRef = { current: client as HubClient | null };
  const hook = renderHook(() => useTaskActivity({ taskId, clientRef }));
  return { client, clientRef, ...hook };
}

describe("useTaskActivity", () => {
  it("reads the first page from after=null and exposes pagination", async () => {
    const { client, result } = setup();
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockResolvedValue(page([{ seq: 0, kind: "prompt", text: "p" }], 5));

    await act(async () => {
      await result.current.retry();
    });
    expect(getActivity).toHaveBeenCalledWith("t1", null, 100);
    expect(result.current.items).toHaveLength(1);
    expect(result.current.hasMore).toBe(true);
    expect(result.current.error).toBeNull();
  });

  it("appends a later page by seq and never duplicates an upserted item", async () => {
    const { client, result } = setup();
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockResolvedValueOnce(
        page([{ seq: 0, kind: "prompt", text: "p" }, { seq: 1, kind: "message", text: "a" }], 2),
      )
      .mockResolvedValueOnce(
        page(
          [
            // The same seq as before, now with a final tool-call status.
            { seq: 1, kind: "message", text: "a" },
            {
              seq: 2,
              kind: "toolCall",
              name: "Read",
              status: "completed",
            },
          ],
          null,
        ),
      );

    await act(async () => {
      await result.current.retry();
    });
    await act(async () => {
      await result.current.loadMore();
    });

    expect(getActivity).toHaveBeenLastCalledWith("t1", 2, 100);
    expect(result.current.items.map((item) => item.seq)).toEqual([0, 1, 2]);
    expect(result.current.items.find((item) => item.seq === 2)?.status).toBe("completed");
    expect(result.current.hasMore).toBe(false);
  });

  it("re-reads the loaded range so a same-seq completion is corrected", async () => {
    const { client, result } = setup();
    vi.spyOn(client, "getTaskActivity")
      .mockResolvedValueOnce(
        page(
          [
            { seq: 0, kind: "prompt", text: "p" },
            { seq: 1, kind: "toolCall", name: "Bash", status: "running" },
          ],
          null,
        ),
      )
      // The Harness flushed the completed form in place; the count is unchanged.
      .mockResolvedValueOnce(
        page(
          [
            { seq: 0, kind: "prompt", text: "p" },
            {
              seq: 1,
              kind: "toolCall",
              name: "Bash",
              output: "ok",
              status: "completed",
            },
          ],
          null,
        ),
      );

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

  it("corrects a same-seq completion beyond the first loaded page", async () => {
    const { client, result } = setup();
    const build = (status: "running" | "completed"): ActivityItem[] =>
      Array.from({ length: 250 }, (_value, seq) =>
        seq === 240
          ? { seq, kind: "toolCall", name: "Read", status }
          : { seq, kind: "message", text: `item ${seq}` },
      );
    const running = build("running");
    const completed = build("completed");
    let corrected = false;
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockImplementation(async (_taskId, after) => {
        const all = corrected ? completed : running;
        const from = after ?? -1;
        const slice = all.filter((item) => item.seq > from).slice(0, 100);
        const last = slice[slice.length - 1];
        const next = last !== undefined && last.seq < 249 ? last.seq : null;
        return page(slice, next);
      });

    await act(async () => {
      await result.current.retry();
    });
    await act(async () => {
      await result.current.loadMore();
    });
    await act(async () => {
      await result.current.loadMore();
    });
    expect(result.current.items).toHaveLength(250);
    expect(result.current.items.find((item) => item.seq === 240)?.status).toBe("running");
    expect(result.current.hasMore).toBe(false);
    getActivity.mockClear();

    corrected = true;
    await act(async () => {
      await result.current.retry();
    });

    expect(result.current.items.find((item) => item.seq === 240)?.status).toBe("completed");
    expect(result.current.items).toHaveLength(250);
    // The walk covered the loaded range, starting from the first page.
    expect(getActivity.mock.calls[0]).toEqual(["t1", null, 100]);
  });

  it("does not fetch past a partially loaded range ending on the page boundary", async () => {
    const { client, result } = setup();
    const all = Array.from({ length: 250 }, (_value, seq) => ({
      seq,
      kind: "message" as const,
      text: `item ${seq}`,
    }));
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockImplementation(async (_taskId, after) => {
        const slice = all.filter((item) => item.seq > (after ?? -1)).slice(0, 100);
        const last = slice[slice.length - 1];
        // The Hub cursor is the last delivered `seq`; 100 rows at seq 0..99.
        const next = last !== undefined && last.seq < 249 ? last.seq : null;
        return page(slice, next);
      });

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items).toHaveLength(100);
    expect(result.current.hasMore).toBe(true);
    getActivity.mockClear();

    // Refresh a 100-row partial range: its cursor already equals the last
    // loaded `seq`, so no second page may be fetched and the range stays 100.
    await act(async () => {
      await result.current.retry();
    });
    expect(getActivity.mock.calls).toEqual([["t1", null, 100]]);
    expect(result.current.items).toHaveLength(100);

    // "Load more" still continues exactly where the loaded range ended.
    getActivity.mockClear();
    await act(async () => {
      await result.current.loadMore();
    });
    expect(getActivity.mock.calls).toEqual([["t1", 99, 100]]);
    expect(result.current.items.map((item) => item.seq)).toEqual(all.slice(0, 200).map(({ seq }) => seq));
  });

  it("reports a read failure, keeps the last items, and retries the same read", async () => {
    const { client, result } = setup();
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockResolvedValueOnce(page([{ seq: 0, kind: "prompt", text: "p" }], null))
      .mockRejectedValueOnce(new HubApiError(503, "Unavailable", "The Hub is restarting."))
      .mockResolvedValueOnce(page([{ seq: 0, kind: "prompt", text: "p" }], null));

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
    // A failed read is repeated as the read it was, never as a mutation.
    expect(getActivity).toHaveBeenCalledTimes(3);
    expect(getActivity.mock.calls[2]).toEqual(["t1", null, 100]);
  });

  it("drops a page that resolves after the Hub session is replaced", async () => {
    const { client, clientRef, result } = setup();
    let resolve!: (value: TaskActivityResponse) => void;
    vi.spyOn(client, "getTaskActivity").mockImplementation(
      () =>
        new Promise<TaskActivityResponse>((settle) => {
          resolve = settle;
        }),
    );

    let read!: Promise<void>;
    act(() => {
      read = result.current.retry();
    });
    clientRef.current = new HubClient({ baseUrl: "", token: "{{SECRET_replaced}}" });
    await act(async () => {
      resolve(page([{ seq: 0, kind: "prompt", text: "stale" }]));
      await read;
    });
    expect(result.current.items).toHaveLength(0);
  });

  it("drops a page that resolves after the selection changed", async () => {
    const client = new HubClient({ baseUrl: "", token: "{{SECRET_selection-test}}" });
    const clientRef: RefObject<HubClient | null> = { current: client };
    let resolve!: (value: TaskActivityResponse) => void;
    vi.spyOn(client, "getTaskActivity").mockImplementation(
      (taskId) =>
        new Promise<TaskActivityResponse>((settle) => {
          if (taskId === "t1") {
            resolve = settle;
          } else {
            settle(page([{ seq: 0, kind: "prompt", text: "new" }], null));
          }
        }),
    );
    const { result, rerender } = renderHook(
      ({ taskId }: { taskId: string }) => useTaskActivity({ taskId, clientRef }),
      { initialProps: { taskId: "t1" } },
    );

    let read!: Promise<void>;
    act(() => {
      read = result.current.retry();
    });
    rerender({ taskId: "t2" });
    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.items[0]?.text).toBe("new");

    await act(async () => {
      resolve(page([{ seq: 0, kind: "prompt", text: "late t1" }], null));
      await read;
    });
    expect(result.current.items[0]?.text).toBe("new");
  });
});

describe("useActivityAutoRead", () => {
  /** A hook pair: the pager plus the automatic first/invalidation read. */
  function setup(options: {
    taskId?: string | null;
    activityCount?: number;
    active?: boolean;
    hint?: ActivityHint | null;
  }) {
    const client = new HubClient({ baseUrl: "", token: "{{SECRET_auto-read}}" });
    const clientRef = { current: client as HubClient | null };
    const initial = {
      taskId: "t1" as string | null,
      activityCount: 2,
      active: true,
      hint: null as ActivityHint | null,
      ...options,
    };
    const getActivity = vi
      .spyOn(client, "getTaskActivity")
      .mockResolvedValue(page([{ seq: 0, kind: "prompt", text: "p" }], null));
    const rendered = renderHook(
      (props: typeof initial) => {
        const state = useTaskActivity({ taskId: props.taskId, clientRef });
        useActivityAutoRead(state, props);
        return state;
      },
      { initialProps: initial },
    );
    return { ...rendered, getActivity };
  }

  it("reads the first page only while the Activity tab is active", async () => {
    const { getActivity, rerender } = setup({ active: false });
    expect(getActivity).not.toHaveBeenCalled();
    await act(async () => {
      rerender({ taskId: "t1", activityCount: 2, active: true, hint: null });
    });
    expect(getActivity).toHaveBeenCalledTimes(1);
  });

  it("re-reads when a hint names its Task, and ignores another Task's hint", async () => {
    const { getActivity, rerender } = setup({});
    await act(async () => {});
    expect(getActivity).toHaveBeenCalledTimes(1);

    // A hint for a different Task must not touch this timeline.
    await act(async () => {
      rerender({
        taskId: "t1",
        activityCount: 2,
        active: true,
        hint: { taskId: "other", revision: 1 },
      });
    });
    expect(getActivity).toHaveBeenCalledTimes(1);

    await act(async () => {
      rerender({
        taskId: "t1",
        activityCount: 2,
        active: true,
        hint: { taskId: "t1", revision: 1 },
      });
    });
    expect(getActivity).toHaveBeenCalledTimes(2);
  });

  it("re-reads on a reconnect hint even with no count change", async () => {
    const { getActivity, rerender } = setup({});
    await act(async () => {});
    expect(getActivity).toHaveBeenCalledTimes(1);
    await act(async () => {
      rerender({ taskId: "t1", activityCount: 2, active: true, hint: { taskId: null, revision: 4 } });
    });
    expect(getActivity).toHaveBeenCalledTimes(2);
  });

  it("asks once per count change and survives a failed read for the next attempt", async () => {
    const { getActivity, rerender } = setup({});
    await act(async () => {});
    getActivity.mockRejectedValueOnce(new Error("offline"));
    await act(async () => {
      rerender({ taskId: "t1", activityCount: 3, active: true, hint: null });
    });
    expect(getActivity).toHaveBeenCalledTimes(2);
    // The same count does not re-trigger a read after the failure...
    await act(async () => {
      rerender({ taskId: "t1", activityCount: 3, active: true, hint: null });
    });
    expect(getActivity).toHaveBeenCalledTimes(2);
    // ...but a later change does, and the explicit Retry is the user's path.
    await act(async () => {
      rerender({ taskId: "t1", activityCount: 4, active: true, hint: null });
    });
    expect(getActivity).toHaveBeenCalledTimes(3);
  });
});
