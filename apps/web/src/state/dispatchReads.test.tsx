import { act, cleanup, render, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { SpaceMessage, SpaceMessagesPage, TaskActivityResponse } from "../api/types";
import { HubApiError } from "../api/http";
import { deferred, emptyRoundStats, makeSnapshot } from "../test/fixtures";
import { DispatchProvider, useDispatchFacts, useTaskPulse } from "./DispatchContext";
import { useReviewHistory } from "./useVisit";
import { useSpaceFeed } from "./useSpaceFeed";
import { useObservations } from "./useObservations";
import { invalidateActivity } from "./taskEntityCache";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("limits observations across replacement Snapshots and refills freed slots", async () => {
  vi.useFakeTimers();
  const tasks = ["a", "b", "c", "d", "e"].map(id => makeSnapshot(id, { status: "running", activityCount: 1 }));
  const reads = tasks.map(() => deferred<TaskActivityResponse>());
  const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>(id => reads[tasks.findIndex(t => t.id === id)].promise);
  const client = { getTaskActivity } as unknown as HubClient;
  const hook = renderHook((next: typeof tasks) => useObservations(client, next, 0, true), { initialProps: tasks });
  hook.rerender([...tasks]);
  hook.rerender([...tasks]);
  expect(getTaskActivity).toHaveBeenCalledTimes(2);
  for (const [index, task] of tasks.entries()) {
    await act(async () => reads[index].resolve({ taskId: task.id, items: [], nextSeq: null, truncated: false }));
    expect(getTaskActivity).toHaveBeenCalledTimes(Math.min(index + 3, tasks.length));
  }
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(hook.result.current.size).toBe(tasks.length);
  hook.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("does not label an old Round list as the latest observation on settlement", async () => {
  vi.useFakeTimers();
  const round = { taskId: "run", number: 1 };
  const getTaskRounds = vi.fn()
    .mockResolvedValueOnce({ rounds: [{ ...round, endedAtMs: null }], nextAfter: null })
    .mockResolvedValueOnce({ rounds: [{ ...round, endedAtMs: 10 }], nextAfter: null });
  const client = { getTaskRounds } as unknown as HubClient;
  const running = makeSnapshot("run", { status: "running", rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const idle = makeSnapshot("run", { status: "idle", rounds: emptyRoundStats({ observed: 1, settled: 1 }) });
  const hook = renderHook((tasks: typeof running[]) => useObservations(client, tasks, 0, true), { initialProps: [running] });
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(hook.result.current.get("run")?.rounds?.[0].endedAtMs).toBeNull();
  hook.rerender([idle]);
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(hook.result.current.get("run")?.rounds?.[0].endedAtMs).toBe(10);
});

it("aborts disconnected observations and ignores their late response after recovery", async () => {
  vi.useFakeTimers();
  const old = deferred<TaskActivityResponse>();
  const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>().mockReturnValueOnce(old.promise)
    .mockResolvedValueOnce({ taskId: "run", items: [], nextSeq: null, truncated: false });
  const client = { getTaskActivity } as unknown as HubClient;
  const tasks = [makeSnapshot("run", { status: "running", activityCount: 1 })];
  const view = renderHook((online: boolean) => useObservations(client, tasks, 0, online), { initialProps: true });
  view.rerender(false);
  expect(getTaskActivity.mock.calls[0][3]?.aborted).toBe(true);
  view.rerender(true);
  await act(() => vi.advanceTimersByTimeAsync(100));
  const current = view.result.current;
  expect(current.has("run")).toBe(true);
  await act(async () => {
    old.resolve({ taskId: "run", items: [], nextSeq: null, truncated: false });
    await vi.advanceTimersByTimeAsync(100);
  });
  expect(view.result.current).toBe(current);
  expect(getTaskActivity).toHaveBeenCalledTimes(2);
});

const posted: SpaceMessage = { id: "sent", spaceId: "a", senderKind: "admin", markdown: "sent",
  createdAtMs: 10, mentions: [], deliveries: [], inInbox: false, visibility: "space" };

it("publishes a passive arrival once and still clears a previous delivery pulse", () => {
  const { result } = renderHook(() => useSpaceFeed(null, "a", true, 0, false));
  const tasks = [makeSnapshot("run", { spaceId: "a" })];
  const inspect = vi.fn();
  const updates: string[][] = [];
  function Reader() {
    updates.push([...useDispatchFacts().pulses]);
    return null;
  }
  const reader = <Reader />;
  const desk = (arrivals: SpaceMessage[]) => (
    <DispatchProvider client={null} connected tasks={tasks} inspect={inspect} byWorker={false}
      feed={{ ...result.current, messages: arrivals, arrivals }}>{reader}</DispatchProvider>
  );
  const view = render(desk([]));
  updates.length = 0;
  view.rerender(desk([posted]));
  expect(updates).toEqual([[]]);
  view.rerender(desk([{ ...posted, deliveries: [{ target: "task:run", outcome: "appended", requestId: "chat_sent_run" }] }]));
  expect(updates.at(-1)).toEqual(["run"]);
  view.rerender(desk([posted]));
  expect(updates.at(-1)).toEqual([]);
});

it("isolates per-task pulse selectors so unrelated cards do not re-render", () => {
  const { result } = renderHook(() => useSpaceFeed(null, "a", true, 0, false));
  const tasks = [makeSnapshot("run", { spaceId: "a" }), makeSnapshot("other", { spaceId: "a" })];
  const inspect = vi.fn();
  let runRenders = 0;
  let otherRenders = 0;
  function RunCard() {
    useTaskPulse("run");
    runRenders++;
    return null;
  }
  function OtherCard() {
    useTaskPulse("other");
    otherRenders++;
    return null;
  }
  const cards = <><RunCard /><OtherCard /></>;
  const desk = (arrivals: SpaceMessage[]) => (
    <DispatchProvider client={null} connected tasks={tasks} inspect={inspect} byWorker={false}
      feed={{ ...result.current, messages: arrivals, arrivals }}>{cards}</DispatchProvider>
  );
  const view = render(desk([]));
  runRenders = 0;
  otherRenders = 0;
  view.rerender(desk([{ ...posted, deliveries: [{ target: "task:run", outcome: "appended", requestId: "chat_sent_run" }] }]));
  expect(runRenders).toBe(1);
  expect(otherRenders).toBe(0);
});

it("rejects the first visit's Chat callbacks on an A-B-A round trip", async () => {
  const listSpaceMessages = vi.fn().mockResolvedValue({ messages: [], nextCursor: null });
  const client = { listSpaceMessages } as unknown as HubClient;
  const { result, rerender } = renderHook((space: string) =>
    useSpaceFeed(client, space, true, 0, true), { initialProps: "a" });
  await act(async () => {});
  const previous = result.current;
  await act(async () => rerender("b"));
  await act(async () => rerender("a"));
  act(() => previous.merge([posted]));
  await act(() => previous.load());
  expect(result.current.messages).toEqual([]);
  expect(listSpaceMessages).toHaveBeenCalledTimes(3);
});

it("does not drop a confirmed first post when a prior empty poll lands", async () => {
  const stale = deferred<SpaceMessagesPage>();
  const listSpaceMessages = vi.fn().mockResolvedValueOnce({ messages: [], nextCursor: null })
    .mockReturnValueOnce(stale.promise).mockResolvedValue({ messages: [posted], nextCursor: null });
  const client = { listSpaceMessages } as unknown as HubClient;
  const { result } = renderHook(() => useSpaceFeed(client, "a", true, 0, true));
  await act(async () => {});
  let poll!: Promise<void>;
  act(() => { poll = result.current.load(); });
  act(() => result.current.merge([posted]));
  await act(async () => { stale.resolve({ messages: [], nextCursor: null }); await poll; });
  expect(result.current.messages).toEqual([posted]);
});

it("does not restore a denied Chat page from a late send receipt", async () => {
  const listSpaceMessages = vi.fn().mockResolvedValueOnce({ messages: [], nextCursor: null })
    .mockRejectedValueOnce(new HubApiError(403, "Forbidden", "no access"));
  const client = { listSpaceMessages } as unknown as HubClient;
  const { result } = renderHook(() => useSpaceFeed(client, "a", true, 0, true));
  await act(async () => {});
  const receipt = result.current.merge;
  await act(() => result.current.load());
  expect(result.current.unavailable).toBe(true);
  act(() => receipt([posted]));
  expect(result.current.unavailable).toBe(true);
  expect(result.current.messages).toEqual([]);
  expect(result.current.arrivals).toEqual([]);
});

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

it("short-circuits unchanged Chat heads before sorting loaded history and republishes changed heads", async () => {
  const row = (id: string, createdAtMs: number): SpaceMessage => ({ id, spaceId: "a", senderKind: "admin",
    markdown: id, createdAtMs, inInbox: false, visibility: "space", mentions: [], deliveries: [] });
  const history = Array.from({ length: 40 }, (_, index) => row(String(index + 1), index + 1));
  let olderReads = 0;
  Object.defineProperty(history[0], "createdAtMs", {
    enumerable: true,
    get() { olderReads += 1; return 1; },
  });
  const head = history.slice(10).reverse();
  const older = history.slice(0, 10).reverse();
  const listSpaceMessages = vi.fn()
    .mockResolvedValueOnce({ messages: head, nextCursor: "older" })
    .mockResolvedValueOnce({ messages: older, nextCursor: null })
    .mockImplementation(async () => ({ messages: head.map(message => structuredClone(message)), nextCursor: "older" }));
  const client = { listSpaceMessages } as unknown as HubClient;
  const hook = renderHook(() => useSpaceFeed(client, "a", true, 0, true));
  await waitFor(() => expect(hook.result.current.ready).toBe(true));
  await act(() => hook.result.current.load(hook.result.current.cursor));
  const full = hook.result.current.messages;
  expect(full.map(message => message.id)).toEqual(history.map(message => message.id));

  olderReads = 0;
  await act(() => hook.result.current.load());
  expect(hook.result.current.messages).toBe(full);
  expect(hook.result.current.messages.map(message => message.id)).toEqual(history.map(message => message.id));
  expect(olderReads).toBe(0);

  head[0] = { ...head[0], markdown: "changed" };
  await act(() => hook.result.current.load());
  expect(hook.result.current.messages).not.toBe(full);
  expect(hook.result.current.messages.map(message => message.id)).toEqual(history.map(message => message.id));
  expect(hook.result.current.messages.at(-1)?.markdown).toBe("changed");
  expect(olderReads).toBeGreaterThan(0);
});

it("publishes no new observation Map when an Activity burst re-reads identical tool data", async () => {
  vi.useFakeTimers();
  let complete = false;
  const getTaskActivity = vi.fn<HubClient["getTaskActivity"]>(async taskId => ({
    taskId,
    items: [{ seq: 5, receivedAtMs: 10, kind: "toolCall",
      data: { name: "Read", status: complete ? "completed" : "running" } }],
    nextSeq: null, truncated: false,
  }));
  const client = { getTaskActivity } as unknown as HubClient;
  const tasks = [makeSnapshot("run", { status: "running", activityCount: 1 })];
  let renders = 0;
  const hook = renderHook(({ list }: { list: typeof tasks }) => {
    renders += 1;
    return useObservations(client, list, 0, true);
  }, { initialProps: { list: tasks } });
  await act(() => vi.advanceTimersByTimeAsync(100));
  const published = hook.result.current;
  expect(published.get("run")?.tools?.[0].status).toBe("running");
  const settledRenders = renders;

  // A new Snapshot array with the same Activity generation re-reads an identical tail.
  hook.rerender({ list: [...tasks] });
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(hook.result.current).toBe(published);
  expect(renders - settledRenders).toBeLessThanOrEqual(1);

  // A real correction still republishes.
  complete = true;
  invalidateActivity(client, "run");
  hook.rerender({ list: [...tasks] });
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(hook.result.current).not.toBe(published);
  expect(hook.result.current.get("run")?.tools?.[0].status).toBe("completed");
});

it("coalesces live revisions during a busy Space read into one trailing head", async () => {
  const pending = deferred<SpaceMessagesPage>();
  const listSpaceMessages = vi.fn<HubClient["listSpaceMessages"]>().mockReturnValueOnce(pending.promise)
    .mockResolvedValue({ messages: [], nextCursor: null });
  const client = { listSpaceMessages } as unknown as HubClient;
  const view = renderHook((revision: number) => useSpaceFeed(client, "a", true, revision, true), { initialProps: 0 });
  view.rerender(1);
  view.rerender(2);
  expect(listSpaceMessages).toHaveBeenCalledOnce();
  await act(async () => pending.resolve({ messages: [], nextCursor: null }));
  expect(listSpaceMessages).toHaveBeenCalledTimes(2);
});

it("keeps background Space Chat polls silent and does not rebuild the poll interval on Inbox revisions", async () => {
  vi.useFakeTimers();
  const listSpaceMessages = vi.fn(async () => ({ messages: [], nextCursor: null }));
  const client = { listSpaceMessages } as unknown as HubClient;
  const busySeen: boolean[] = [];
  const view = renderHook(({ revision }: { revision: number }) => {
    const feed = useSpaceFeed(client, "a", true, revision, false);
    busySeen.push(feed.busy);
    return feed;
  }, { initialProps: { revision: 0 } });
  await act(async () => { await Promise.resolve(); });
  const initialCalls = listSpaceMessages.mock.calls.length;
  busySeen.length = 0;
  // Burst of Inbox revisions: each asks for a head read, none toggles busy.
  for (let revision = 1; revision <= 20; revision += 1) {
    view.rerender({ revision });
    await act(async () => { await Promise.resolve(); });
  }
  expect(listSpaceMessages.mock.calls.length).toBe(initialCalls + 20);
  expect(busySeen.every((busy) => !busy)).toBe(true);
  // The steady 30s timer still fires once per interval.
  listSpaceMessages.mockClear();
  await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
  expect(listSpaceMessages).toHaveBeenCalledTimes(1);
  view.unmount();
  expect(vi.getTimerCount()).toBe(0);
});
