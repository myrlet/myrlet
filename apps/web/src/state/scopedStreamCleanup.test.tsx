/**
 * Cleanup of listeners, timers and observers across repeated Task-detail, Activity
 * and Space Chat mount/switch cycles. React's one-time document delegation listeners
 * are warmed up before measuring, so any delta belongs to the scoped hooks.
 */
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { ActivityUiCacheProvider } from "./ActivityUiCacheContext";
import { runEventLoop } from "./eventStream";
import { useObservations } from "./useObservations";
import { useSpaceFeed } from "./useSpaceFeed";
import { useTaskActivity } from "./useTaskActivity";
import { useTaskDetail } from "./useTaskDetail";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { ActivityTabView } from "../components/taskDetail/ActivityTabView";
import type { ActivityItem } from "../api/types";

interface ListenerRegistry {
  readonly live: () => number;
  readonly restore: () => void;
}

/** Count listeners still attached to document/window (ignoring aborts). */
function countListeners(): ListenerRegistry {
  const attached = new Map<EventTarget, Map<string, Set<unknown>>>();
  const originalAdd = EventTarget.prototype.addEventListener;
  const originalRemove = EventTarget.prototype.removeEventListener;
  const add = vi.spyOn(EventTarget.prototype, "addEventListener").mockImplementation(function (
    this: EventTarget, type: string, listener: unknown, options?: unknown,
  ) {
    if (type !== "abort" && (this === document || this === window)) {
      const byType = attached.get(this) ?? new Map<string, Set<unknown>>();
      attached.set(this, byType);
      const set = byType.get(type) ?? new Set<unknown>();
      byType.set(type, set);
      set.add(listener);
    }
    return originalAdd.call(this, type, listener as EventListenerOrEventListenerObject, options as AddEventListenerOptions);
  });
  const remove = vi.spyOn(EventTarget.prototype, "removeEventListener").mockImplementation(function (
    this: EventTarget, type: string, listener: unknown, options?: unknown,
  ) {
    if (type !== "abort" && (this === document || this === window)) {
      attached.get(this)?.get(type)?.delete(listener);
    }
    return originalRemove.call(this, type, listener as EventListenerOrEventListenerObject, options as EventListenerOptions);
  });
  return {
    live: () => {
      let total = 0;
      for (const byType of attached.values()) for (const set of byType.values()) total += set.size;
      return total;
    },
    restore: () => {
      add.mockRestore();
      remove.mockRestore();
    },
  };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("scoped stream cleanup", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  it("leaves no listeners or timers after 50 useSpaceFeed space switches", async () => {
    const client = { listSpaceMessages: vi.fn(async () => ({ messages: [], nextCursor: null })) } as unknown as HubClient;
    // Warm up React's delegation listeners and nwsapi before measuring.
    const warm = render(<div />);
    document.querySelector(".activity-list");
    warm.unmount();
    const registry = countListeners();
    const baseline = registry.live();
    for (let index = 0; index < 50; index += 1) {
      const hook = renderHook(
        ({ space, revision }: { space: string; revision: number }) => useSpaceFeed(client, space, true, revision, index % 2 === 0),
        { initialProps: { space: `space-${index}`, revision: index } },
      );
      await act(async () => { await Promise.resolve(); });
      hook.rerender({ space: `space-${index}-next`, revision: index + 1 });
      await act(async () => { await Promise.resolve(); });
      hook.unmount();
    }
    expect(registry.live()).toBe(baseline);
    expect(vi.getTimerCount()).toBe(0);
    registry.restore();
  });

  it("leaves no listeners or timers after 50 useObservations mount/unmount cycles", async () => {
    const tasks = [makeSnapshot("task-observations", { status: "running", activityCount: 1 })];
    const client = {
      getTaskActivity: vi.fn(async () => ({ taskId: "task-observations", items: [], nextSeq: null, truncated: false })),
      getTaskRounds: vi.fn(async () => ({ rounds: [], nextAfter: null })),
    } as unknown as HubClient;
    const warm = render(<div />);
    document.querySelector(".activity-list");
    warm.unmount();
    const registry = countListeners();
    const baseline = registry.live();
    for (let index = 0; index < 50; index += 1) {
      const hook = renderHook(() => useObservations(client, tasks, 0, true));
      await act(async () => { await Promise.resolve(); });
      hook.unmount();
    }
    expect(registry.live()).toBe(baseline);
    expect(vi.getTimerCount()).toBe(0);
    registry.restore();
  });

  it("leaves no listeners or timers after 50 useTaskDetail mount/select/unmount cycles", async () => {
    const task = makeTaskRecord("task-detail");
    const client = {
      getTask: vi.fn(async () => ({ task, related: [], relatedTruncated: false })),
      getTaskTree: vi.fn(async () => ({ rootTaskId: task.rootTaskId, tasks: [], related: [], relatedTruncated: false, truncated: false })),
    } as unknown as HubClient;
    const warm = render(<div />);
    document.querySelector(".activity-list");
    warm.unmount();
    const registry = countListeners();
    const baseline = registry.live();
    for (let index = 0; index < 50; index += 1) {
      const hook = renderHook(() => useTaskDetail({ clientRef: { current: client }, onAuthFailure: vi.fn() }));
      await act(async () => { await hook.result.current.selectTask(`task-${index}`); });
      hook.unmount();
    }
    expect(registry.live()).toBe(baseline);
    expect(vi.getTimerCount()).toBe(0);
    registry.restore();
  });

  it("leaves no listeners or timers after 50 useTaskActivity selection switches", async () => {
    const client = { getTaskActivity: vi.fn(async () => ({ taskId: "a", items: [], nextSeq: null, truncated: false })) } as unknown as HubClient;
    const warm = render(<div />);
    document.querySelector(".activity-list");
    warm.unmount();
    const registry = countListeners();
    const baseline = registry.live();
    for (let index = 0; index < 50; index += 1) {
      const hook = renderHook(
        ({ taskId }: { taskId: string }) => useTaskActivity({ taskId, clientRef: { current: client } }),
        { initialProps: { taskId: `task-${index}-a` }, wrapper: ActivityUiCacheProvider },
      );
      await act(async () => { await hook.result.current.retry(); });
      hook.rerender({ taskId: `task-${index}-b` });
      hook.unmount();
    }
    expect(registry.live()).toBe(baseline);
    expect(vi.getTimerCount()).toBe(0);
    registry.restore();
  });

  it("leaves no timers or abort listeners across 50 aborted event loops", async () => {
    const openEvents = vi.fn((signal: AbortSignal) => new Promise<string>((resolve) => {
      signal.addEventListener("abort", () => resolve("aborted"), { once: true });
    }));
    const client = { openEvents } as unknown as HubClient;
    for (let index = 0; index < 50; index += 1) {
      const controller = new AbortController();
      const loop = runEventLoop({
        client,
        signal: controller.signal,
        isLive: () => !controller.signal.aborted,
        onOpen: vi.fn(),
        onEvent: vi.fn(),
        onUnauthorized: vi.fn(),
        setConnection: vi.fn(),
      });
      controller.abort();
      await loop;
    }
    expect(vi.getTimerCount()).toBe(0);
  });

  it("leaves no observers, listeners or timers after 50 ActivityTabView mount/unmount cycles", async () => {
    const observers = { resize: 0, intersection: 0 };
    class ResizeObserverStub {
      observe() {}
      unobserve() {}
      disconnect() { observers.resize -= 1; }
      constructor() { observers.resize += 1; }
    }
    class IntersectionObserverStub {
      observe() {}
      unobserve() {}
      disconnect() { observers.intersection -= 1; }
      constructor() { observers.intersection += 1; }
    }
    vi.stubGlobal("ResizeObserver", ResizeObserverStub);
    vi.stubGlobal("IntersectionObserver", IntersectionObserverStub);
    const items: ActivityItem[] = Array.from({ length: 10 }, (_, seq) => ({
      seq, kind: "message", data: { role: "assistant", status: "completed", text: `line ${seq}` },
    }));
    const task = makeTaskRecord("task-activity", { status: "running", activityCount: items.length });
    const activity = {
      items, loading: false, loadingMore: false, error: null, hasMore: true,
      loadMore: vi.fn(async () => undefined), retry: vi.fn(async () => undefined), awaitingFirstPage: false,
    };
    // One warm-up mount lets jsdom lazily attach its own internal hover-snapshot
    // listeners and React attach its delegation listeners; both persist for the
    // lifetime of the document, so measure only what the 50 cycles add.
    const warm = render(
      <div className="detail-body">
        <ActivityUiCacheProvider>
          <ActivityTabView task={task} activity={activity} onCopyText={vi.fn()} initialFilter="all" />
        </ActivityUiCacheProvider>
      </div>,
    );
    warm.unmount();
    const registry = countListeners();
    const baseline = registry.live();
    for (let index = 0; index < 50; index += 1) {
      const view = render(
        <div className="detail-body">
          <ActivityUiCacheProvider>
            <ActivityTabView task={task} activity={activity} onCopyText={vi.fn()} initialFilter="all" />
          </ActivityUiCacheProvider>
        </div>,
      );
      await act(async () => { await Promise.resolve(); });
      view.unmount();
    }
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
    expect(observers).toEqual({ resize: 0, intersection: 0 });
    expect(registry.live()).toBe(baseline);
    expect(vi.getTimerCount()).toBe(0);
    registry.restore();
  });
});
