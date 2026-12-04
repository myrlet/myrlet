/**
 * Read-only Activity timeline for one Task.
 *
 * The Hub stores one row per `(taskId, seq)` and never carries item bodies on the
 * Task record; pages come from `GET /v1/tasks/{id}/activity?after=&limit=`. A
 * page load is fenced to the selected Task and the live Hub session, so a late
 * page for an abandoned selection or a replaced session never commits.
 *
 * `task.activity` is only an invalidation hint: the Activity tab re-reads itself
 * when a hint names its Task (or when the SSE stream reconnects and may have
 * missed one). Nothing polls, and unrelated Activity on the Hub reads nothing.
 * A re-read walks the pages already loaded, so a `toolCall` that was captured
 * `running` and later replaced in place by its completed form is corrected even
 * when the Task's `activityCount` did not change and the item is beyond the
 * first page. Item identity is `seq`, so a re-read keeps expansion, focus, and
 * the list's scroll position.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import type { ActivityItem, TaskActivityResponse } from "../api/types";

const PAGE_SIZE = 100;

export interface TaskActivityState {
  readonly items: readonly ActivityItem[];
  readonly loading: boolean;
  readonly loadingMore: boolean;
  readonly error: string | null;
  readonly hasMore: boolean;
  readonly loadMore: () => Promise<void>;
  /** Re-read the loaded range; the tab's explicit Retry for a failed read. */
  readonly retry: () => Promise<void>;
  /**
   * The tab has captured items but nothing has been read yet: the first read is
   * expected to start now. It is derived from existing state (no loaded range
   * for this Task, no failure, a readable Task and session) rather than from an
   * effect, so it is already honest on the first paint. It clears as soon as a
   * read starts or fails, and it is false when no read can start, so the tab
   * never claims to be loading forever.
   */
  readonly awaitingFirstPage: boolean;
}

/**
 * Session-wide Activity invalidation: `revision` counts frames, `taskId` names
 * the Task they were about (`null` only for a reconnect, which asks any open
 * Activity tab to re-read). The Activity tab filters by its current selection.
 */
export interface ActivityHint {
  /** Hub time of a real Activity event. Reconnect invalidations have no event time. */
  readonly createdAtMs?: number;
  readonly revision: number;
  readonly taskId: string | null;
}

interface UseTaskActivityOptions {
  readonly taskId: string | null;
  readonly clientRef: RefObject<HubClient | null>;
}

/** One Activity range plus the cursor needed to fetch the next page. */
interface LoadedActivity {
  readonly taskId: string;
  /** The session client that produced the range; a new session never inherits it. */
  readonly client: HubClient;
  readonly items: ActivityItem[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

/**
 * Session-scoped Activity cache; survives Inspector subtree remounts. Entries
 * are tagged with their session client so signing in to another Hub can never
 * show the previous session's timeline for a reused Task ID.
 */
const activityCache = new Map<string, LoadedActivity>();

/** Cap the cache so a long session cannot hold every Task ever inspected. */
const ACTIVITY_CACHE_LIMIT = 64;

type LoadMode = "first" | "more" | "refresh";

function mergeItems(current: readonly ActivityItem[], incoming: readonly ActivityItem[]) {
  const bySeq = new Map<number, ActivityItem>();
  for (const item of current) {
    bySeq.set(item.seq, item);
  }
  for (const item of incoming) {
    bySeq.set(item.seq, item);
  }
  return Array.from(bySeq.values()).sort((left, right) => left.seq - right.seq);
}

function lastSeq(items: readonly ActivityItem[]): number | null {
  return items.length === 0 ? null : items[items.length - 1].seq;
}

/**
 * Re-read every page the tab already shows, starting at `seq 0`.
 *
 * `after` is exclusive and pages are contiguous, so walking the cursor rebuilds
 * the loaded range exactly and picks up an item whose content changed in place.
 * A complete range keeps walking until the Hub has no more items, so newly
 * appended Activity appears too; a partially loaded range stops as soon as the
 * cursor reaches its last loaded `seq` and leaves "Load more" to grow it, so a
 * short page never triggers a fetch beyond what the tab already shows. The page
 * budget is derived from the loaded range, so a re-read can never walk an
 * unbounded timeline.
 */
async function readLoadedRange(
  client: HubClient,
  taskId: string,
  previous: LoadedActivity | null,
): Promise<LoadedActivity> {
  if (previous === null) {
    const page = await client.getTaskActivity(taskId, null, PAGE_SIZE);
    return {
      taskId,
      client,
      items: page.items,
      nextAfter: page.nextSeq ?? null,
      hasMore: page.truncated,
    };
  }

  const upTo = lastSeq(previous.items);
  const extend = !previous.hasMore;
  const pageBudget = Math.ceil(previous.items.length / PAGE_SIZE) + 2;
  const items = new Map<number, ActivityItem>(
    previous.items.map((item) => [item.seq, item]),
  );
  let after: number | null = null;
  let nextAfter: number | null = null;
  let hasMore = false;

  for (let pageIndex = 0; pageIndex < pageBudget; pageIndex += 1) {
    const page: TaskActivityResponse = await client.getTaskActivity(
      taskId,
      after,
      PAGE_SIZE,
    );
    for (const item of page.items) {
      // A partial range is refreshed exactly as loaded; only a complete range
      // extends into new Activity. "Load more" is the sole way to grow it.
      if (extend || upTo === null || item.seq <= upTo) {
        items.set(item.seq, item);
      }
    }
    nextAfter = page.nextSeq ?? null;
    hasMore = page.truncated;
    if (!page.truncated || nextAfter === null) {
      break;
    }
    // A partially loaded range stops once the cursor reaches the last `seq` it
    // already shows; only a complete range keeps extending into new Activity.
    // (`after` is exclusive, so equality still leaves a later page.)
    if (!extend && upTo !== null && nextAfter >= upTo) {
      break;
    }
    after = nextAfter;
  }

  if (!extend && upTo !== null) {
    // The cursor stays at the loaded range's end, not at whatever page the
    // walk happened to read last, so "Load more" continues where it left off.
    nextAfter = upTo;
  }

  const merged = Array.from(items.values()).sort((left, right) => left.seq - right.seq);
  return { taskId, client, items: merged, nextAfter, hasMore };
}

export function useTaskActivity({
  taskId,
  clientRef,
}: UseTaskActivityOptions): TaskActivityState {
  const [loaded, setLoaded] = useState<LoadedActivity | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tokenRef = useRef(0);
  const mountedRef = useRef(true);
  /** The render-current Task, so a stale response is fenced before effects run. */
  const currentTaskRef = useRef<string | null>(taskId);
  currentTaskRef.current = taskId;
  /** The latest committed range, readable without capturing stale state. */
  const loadedRef = useRef<LoadedActivity | null>(null);
  /** The mode whose read failed, so Retry repeats exactly that read. */
  const failedModeRef = useRef<LoadMode | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const commit = useCallback((next: LoadedActivity | null) => {
    loadedRef.current = next;
    if (next !== null) {
      activityCache.set(next.taskId, next);
      if (activityCache.size > ACTIVITY_CACHE_LIMIT) {
        const oldest = activityCache.keys().next().value;
        if (oldest !== undefined && oldest !== next.taskId) {
          activityCache.delete(oldest);
        }
      }
    }
    setLoaded(next);
  }, []);

  /** A cached range, but only when the live session client produced it. */
  const cachedFor = useCallback(
    (id: string | null): LoadedActivity | null => {
      if (id === null) return null;
      const entry = activityCache.get(id) ?? null;
      return entry !== null && entry.client === clientRef.current ? entry : null;
    },
    [clientRef],
  );

  const load = useCallback(
    async (mode: LoadMode): Promise<void> => {
      const client = clientRef.current;
      const requestTaskId = taskId;
      // Either an unreadable Task read or no session means no read can start.
      if (requestTaskId === null || client === null) {
        return;
      }
      const previous = loadedRef.current;
      const usablePrevious = previous !== null && previous.client === client ? previous : null;
      if (mode === "more" && (usablePrevious === null || usablePrevious.nextAfter === null)) {
        return;
      }

      const token = ++tokenRef.current;
      const isCurrent = () =>
        mountedRef.current &&
        tokenRef.current === token &&
        clientRef.current === client &&
        currentTaskRef.current === requestTaskId;

      // The read is starting now, so no placeholder is needed any more: the
      // `loading` state carries it from here.
      if (mode === "more") {
        setLoadingMore(true);
      } else {
        setLoading(true);
      }
      setError(null);
      failedModeRef.current = null;

      try {
        let next: LoadedActivity;
        if (mode === "more" && usablePrevious !== null) {
          const page = await client.getTaskActivity(
            requestTaskId,
            usablePrevious.nextAfter,
            PAGE_SIZE,
          );
          next = {
            taskId: requestTaskId,
            client,
            items: mergeItems(usablePrevious.items, page.items),
            nextAfter: page.nextSeq ?? null,
            hasMore: page.truncated,
          };
        } else if (mode === "refresh") {
          next = await readLoadedRange(client, requestTaskId, usablePrevious);
        } else {
          const page = await client.getTaskActivity(requestTaskId, null, PAGE_SIZE);
          next = {
            taskId: requestTaskId,
            client,
            items: page.items,
            nextAfter: page.nextSeq ?? null,
            hasMore: page.truncated,
          };
        }
        if (!isCurrent()) {
          return;
        }
        commit(next);
      } catch (loadError) {
        if (!isCurrent()) {
          return;
        }
        failedModeRef.current = mode;
        setError(
          loadError instanceof Error
            ? loadError.message
            : "The Activity timeline could not be loaded.",
        );
      } finally {
        if (isCurrent()) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [clientRef, commit, taskId],
  );

  /**
   * A new selection starts empty; the tab body decides when to read it.
   *
   * The reset runs once per Task id, not once per effect invocation: React's
   * development double-invoke would otherwise bump `tokenRef` after the first
   * read had started, invalidating its commit while `useActivityAutoRead`
   * (which marks the attempt as seen) never retries — the tab then stayed on
   * "Loading Activity…" forever.
   */
  const resetForRef = useRef<string | null>(null);
  useEffect(() => {
    if (resetForRef.current === taskId) {
      return;
    }
    resetForRef.current = taskId;
    tokenRef.current += 1;
    failedModeRef.current = null;
    commit(taskId === null ? null : cachedFor(taskId));
    setLoading(false);
    setLoadingMore(false);
    setError(null);
  }, [cachedFor, commit, taskId]);

  const loadMore = useCallback(() => load("more"), [load]);
  const retry = useCallback(
    () => load(failedModeRef.current ?? (loadedRef.current === null ? "first" : "refresh")),
    [load],
  );

  const current =
    loaded !== null && loaded.taskId === taskId && loaded.client === clientRef.current
      ? loaded
      : cachedFor(taskId);

  /*
   * The first page has been asked for but has neither arrived nor failed yet.
   * This is derived, so it is already true on the first paint of an open tab —
   * before any effect runs — and it is false when no read can start (no Task
   * selection, no Hub session) or after a failure, so the tab never claims a
   * read that will not happen.
   */
  const awaitingFirstPage =
    current === null &&
    taskId !== null &&
    clientRef.current !== null &&
    !loading &&
    !loadingMore &&
    error === null;

  return {
    items: current?.items ?? [],
    loading,
    loadingMore,
    error,
    hasMore: current?.hasMore ?? false,
    loadMore,
    retry,
    awaitingFirstPage,
  };
}

/**
 * Read the first Activity page when the tab opens, and re-read the loaded range
 * when the Task's `activityCount` changes or a `task.activity` hint names this
 * Task. A hint that arrives while another tab is open is kept and applied when
 * Activity becomes visible again. Never re-reads on an unrelated hint, and
 * waits for an in-flight read so "Load more" is not discarded by a refresh.
 */
export function useActivityAutoRead(
  state: TaskActivityState,
  options: {
    readonly taskId: string | null;
    readonly activityCount: number;
    readonly active: boolean;
    readonly hint: ActivityHint | null;
  },
): void {
  const seenRef = useRef<{ taskId: string | null; count: number; revision: number }>({
    taskId: null,
    count: -1,
    revision: 0,
  });
  const { retry, items, loading, loadingMore } = state;
  const { taskId, activityCount, active, hint } = options;

  useEffect(() => {
    if (!active || taskId === null || loading || loadingMore) {
      return;
    }
    const relevantRevision =
      hint !== null && (hint.taskId === null || hint.taskId === taskId)
        ? hint.revision
        : null;
    const seen = seenRef.current;
    const taskChanged = seen.taskId !== taskId;
    const countChanged = seen.count !== activityCount;
    const revisionChanged =
      relevantRevision !== null && seen.revision !== relevantRevision;
    if (taskChanged && items.length > 0 && !countChanged && !revisionChanged) {
      seenRef.current = { taskId, count: activityCount, revision: seen.revision };
      return;
    }
    if (!taskChanged && !countChanged && !revisionChanged) {
      return;
    }
    seenRef.current = {
      taskId,
      count: activityCount,
      revision: relevantRevision ?? (taskChanged ? 0 : seen.revision),
    };
    void retry();
  }, [
    active,
    activityCount,
    hint,
    items.length,
    loading,
    loadingMore,
    retry,
    taskId,
  ]);
}
