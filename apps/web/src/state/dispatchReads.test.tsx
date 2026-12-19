import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { SpaceMessage } from "../api/types";
import { emptyRoundStats, makeSnapshot } from "../test/fixtures";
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
