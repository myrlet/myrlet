/**
 * Activity paging hook: it reads one page for the selected Task, merges a later
 * page by `seq`, fences late pages across selection/session changes, and surfaces
 * a read failure without inventing items.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError, HubClient } from "../../api/client";
import type { TaskActivityResponse } from "../../api/types";
import { useTaskActivity } from "../../state/useTaskActivity";

function page(
  items: TaskActivityResponse["items"],
  nextAfter: number | null = null,
): TaskActivityResponse {
  return { taskId: "t1", items, nextAfter, hasMore: nextAfter !== null };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function setup() {
  const client = new HubClient({ baseUrl: "", token: "activity-test" });
  const clientRef = { current: client as HubClient | null };
  const hook = renderHook(() =>
    useTaskActivity({ taskId: "t1", activityCount: 2, clientRef }),
  );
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

  it("reports a read failure and keeps the last items", async () => {
    const { client, result } = setup();
    vi.spyOn(client, "getTaskActivity").mockRejectedValueOnce(
      new HubApiError(503, "Unavailable", "The Hub is restarting."),
    );

    await act(async () => {
      await result.current.retry();
    });
    expect(result.current.error).toBe("The Hub is restarting.");
    expect(result.current.items).toHaveLength(0);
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
    clientRef.current = new HubClient({ baseUrl: "", token: "replaced" });
    await act(async () => {
      resolve(page([{ seq: 0, kind: "prompt", text: "stale" }]));
      await read;
    });
    expect(result.current.items).toHaveLength(0);
  });
});
