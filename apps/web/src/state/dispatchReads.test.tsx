import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { SpaceMessage } from "../api/types";
import { emptyRoundStats, makeSnapshot } from "../test/fixtures";
import { useSpaceFeed } from "./useSpaceFeed";
import { useObservations } from "./useObservations";

afterEach(cleanup);

it("follows sparse Activity sequences and keeps the last event even when Round reads fail", async () => {
  const getTaskActivity = vi.fn().mockResolvedValueOnce({ taskId: "run", items: [], nextSeq: 800, truncated: true })
    .mockResolvedValueOnce({ taskId: "run", items: [{ kind: "toolCall", data: { name: "Read" }, seq: 902, receivedAtMs: 555 }], nextSeq: null, truncated: false });
  const client = { getTaskActivity, getTaskRounds: vi.fn().mockRejectedValue(new Error("unavailable")) } as unknown as HubClient;
  const tasks = [makeSnapshot("run", { status: "running", activityCount: 400, rounds: emptyRoundStats({ observed: 1 }) })];
  const hook = renderHook(() => useObservations(client, tasks, 0, true));
  await waitFor(() => expect(hook.result.current.get("run")?.last).toEqual({ time: 555, seq: 902, label: "Read" }));
  expect(getTaskActivity).toHaveBeenLastCalledWith("run", 800, 100, expect.any(AbortSignal));
  hook.unmount();
  expect(getTaskActivity.mock.calls[0][3].aborted).toBe(true);
});

it("isolates Space changes, historical pagination and live deliveries", async () => {
  const row = (id: string, spaceId = "a"): SpaceMessage => ({ id, spaceId, senderKind: "admin", markdown: id,
    createdAtMs: Number(id), inInbox: false, visibility: "space", mentions: [], deliveries: [] });
  const listSpaceMessages = vi.fn().mockResolvedValueOnce({ messages: [row("2")], nextCursor: "cursor" })
    .mockResolvedValueOnce({ messages: [row("1")], nextCursor: null })
    .mockResolvedValueOnce({ messages: [row("3"), row("2")], nextCursor: "cursor" })
    .mockResolvedValueOnce({ messages: [row("4", "b")], nextCursor: null });
  const client = { listSpaceMessages } as unknown as HubClient;
  const hook = renderHook((space: string) => useSpaceFeed(client, space, true, 0, true), { initialProps: "a" });
  await waitFor(() => expect(hook.result.current.ready).toBe(true));
  const old = hook.result.current;
  await act(async () => old.load(old.cursor));
  expect(hook.result.current.arrivals).toEqual([]);
  await act(async () => old.load());
  expect(hook.result.current.arrivals.map(m => m.id)).toEqual(["3"]);
  expect(hook.result.current.messages.map(m => m.id)).toEqual(["1", "2", "3"]);
  hook.rerender("b");
  await waitFor(() => expect(hook.result.current.ready).toBe(true));
  act(() => old.merge([row("5")]));
  expect(hook.result.current.messages.map(m => m.id)).toEqual(["4"]);
  expect(hook.result.current.arrivals).toEqual([]);
});
