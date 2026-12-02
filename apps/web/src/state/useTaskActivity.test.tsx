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
import type { ActivityItem, TaskActivityResponse } from "../api/types";
import { useTaskActivity } from "./useTaskActivity";

afterEach(cleanup);

function item(seq: number): ActivityItem {
  return { seq, kind: "message", text: `message ${seq}` };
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
