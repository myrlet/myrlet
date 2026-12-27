import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { SpaceMessage, TaskActivityResponse } from "../api/types";
import { deferred, emptyRoundStats, makeSnapshot } from "../test/fixtures";
import { useReviewHistory } from "./useVisit";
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
  expect(hook.result.current.get("run")?.activity).toEqual([[902, 555]]);
  expect(getTaskActivity).toHaveBeenLastCalledWith("run", 800, 100, expect.any(AbortSignal));
  hook.unmount();
  expect(getTaskActivity.mock.calls[0][3].aborted).toBe(false);
});

it("cancels only in-flight observations on session switch and unmount, not every prior read", async () => {
  const pending = deferred<TaskActivityResponse>();
  const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>().mockImplementation(async taskId => {
    if (taskId === "active") return pending.promise;
    return { taskId, items: [], nextSeq: null, truncated: false };
  });
  const reads: Pick<HubClient, "getTaskActivity"> = { getTaskActivity };
  const tasks = [...Array.from({ length: 16 }, (_, i) => String(i)), "active"]
    .map(id => makeSnapshot(id, { status: "running", activityCount: 1 }));
  const view = renderHook((client: HubClient) => useObservations(client, tasks, 0, true), {
    initialProps: reads as HubClient,
  });
  await waitFor(() => expect(view.result.current.size).toBe(16));
  const completed = getTaskActivity.mock.calls.slice(0, 16).map(call => call[3]);
  const active = getTaskActivity.mock.calls[16][3];
  expect(active?.aborted).toBe(false);
  view.rerender({ ...reads } as HubClient);
  expect(active?.aborted).toBe(true);
  expect(completed.every(signal => signal?.aborted === false)).toBe(true);
  await waitFor(() => expect(getTaskActivity).toHaveBeenCalledTimes(34));
  const current = getTaskActivity.mock.calls[33][3];
  expect(current?.aborted).toBe(false);
  view.unmount();
  expect(current?.aborted).toBe(true);
  await act(async () => pending.resolve({ taskId: "active", items: [], nextSeq: null, truncated: false }));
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

it("reads earlier PR reports through the visit boundary without changing the visible page", async () => {
  const row = (createdAtMs: number): SpaceMessage => ({ id: String(createdAtMs), spaceId: "a", senderKind: "admin", createdAtMs,
    markdown: "[merged] https://github.com/org/repo/pull/42", inInbox: false, visibility: "space", mentions: [], deliveries: [] });
  const listSpaceMessages = vi.fn().mockResolvedValueOnce({ messages: [row(20)], nextCursor: "first" })
    .mockResolvedValueOnce({ messages: [row(15)], nextCursor: "second" })
    .mockResolvedValueOnce({ messages: [row(12), row(8)], nextCursor: "third" });
  const client = { listSpaceMessages } as unknown as HubClient;
  const hook = renderHook(() => {
    const feed = useSpaceFeed(client, "a", true, 0, true);
    return { history: useReviewHistory(client, feed, 10), feed };
  });
  await waitFor(() => expect(hook.result.current.history.rows?.map(m => m.createdAtMs)).toEqual([12, 15]));
  expect(hook.result.current.feed.messages.map(m => m.createdAtMs)).toEqual([20]);
  expect(listSpaceMessages).toHaveBeenCalledTimes(3);
});

it("keeps recent PR reports available on an ordinary reload without opening a digest", async () => {
  const row: SpaceMessage = { id: "latest", spaceId: "a", senderKind: "admin", createdAtMs: Date.now(),
    markdown: "New handoff", inInbox: false, visibility: "space", mentions: [], deliveries: [] };
  const earlier = { ...row, id: "earlier", markdown: "[merged] https://github.com/org/a/pull/1", createdAtMs: Date.now() - 3600000 };
  const listSpaceMessages = vi.fn().mockResolvedValueOnce({ messages: [row], nextCursor: "before" })
    .mockResolvedValueOnce({ messages: [earlier], nextCursor: null });
  const client = { listSpaceMessages } as unknown as HubClient;
  const hook = renderHook(() => useReviewHistory(client, useSpaceFeed(client, "a", true, 0, false)));
  await waitFor(() => expect(hook.result.current.rows).toEqual([earlier]));
  expect(listSpaceMessages).toHaveBeenCalledTimes(2);
});

it("keeps the last two tool summaries and marks actual errors by seq", async () => {
  const items = [1, 2, 3].map(seq => ({ seq, receivedAtMs: seq, kind: "toolCall",
    data: { name: "Read", status: "completed", isError: seq === 2, input: { path: `file${seq}` } } }));
  const client = { getTaskActivity: vi.fn().mockResolvedValue({ taskId: "run", items, nextSeq: null, truncated: false }) } as unknown as HubClient;
  const tasks = [makeSnapshot("run", { status: "running", activityCount: 3 })];
  const view = renderHook(() => useObservations(client, tasks, 0, true));
  await waitFor(() => expect(view.result.current.get("run")?.tools?.map(t => t.summary)).toEqual(["Read · file2", "Read · file3"]));
  expect(view.result.current.get("run")?.toolErrors).toEqual(new Set([2]));
});

it("publishes cached rounds when switching to Timeline before the batch timer fires", async () => {
  const getTaskRounds = vi.fn().mockResolvedValue({ rounds: [{ taskId: "run", number: 1 }], nextAfter: null });
  const client = { getTaskRounds } as unknown as HubClient;
  const tasks = [makeSnapshot("run", { status: "running", rounds: emptyRoundStats({ observed: 1 }) })];
  const hook = renderHook((hours: number) => useObservations(client, tasks, hours, true), { initialProps: 0 });
  await act(async () => {});
  hook.rerender(12);
  expect(hook.result.current.get("run")?.rounds?.[0].number).toBe(1);
  expect(getTaskRounds).toHaveBeenCalledTimes(1);
});

it("does not republish identical Chat polls but observes same-id receipt changes", async () => {
  const message: SpaceMessage = { id: "m", spaceId: "a", senderKind: "admin", markdown: "@owner",
    createdAtMs: 10, mentions: ["owner"], deliveries: [], inInbox: false, visibility: "space" };
  const listSpaceMessages = vi.fn(async () => ({ messages: [structuredClone(message)], nextCursor: null }));
  const client = { listSpaceMessages } as unknown as HubClient;
  const { result } = renderHook(() => useSpaceFeed(client, "a", true, 0, true));
  await waitFor(() => expect(result.current.ready).toBe(true));
  const first = result.current.messages;
  await act(() => result.current.load());
  expect(result.current.messages).toBe(first);
  message.deliveries = [{ target: "owner", outcome: "attention" }];
  await act(() => result.current.load());
  expect(result.current.messages).not.toBe(first);
  expect(result.current.messages[0].deliveries).toEqual(message.deliveries);
  expect(result.current.arrivals).toEqual([]);
});
