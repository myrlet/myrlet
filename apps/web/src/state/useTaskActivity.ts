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

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { isAbortError } from "../api/http";
import type { ActivityItem } from "../api/types";
import {
  PAGE_SIZE,
  activityCacheKey,
  cacheActivity,
  mergeItems,
  readLoadedRange,
} from "./activityRange";
import { useActivityRanges } from "./ActivityUiCacheContext";
import type { LoadedActivity } from "./activityRange";

export interface TaskActivityState {
  readonly items: readonly ActivityItem[];
  readonly loading: boolean;
  readonly loadingMore: boolean;
  readonly error: string | null;
  readonly hasMore: boolean;
  readonly loadMore: () => Promise<void>;
  /** Explicit Retry repeats the failed page; invalidation always reconciles from the head. */
  readonly retry: (mode?: "refresh") => Promise<void>;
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

type LoadMode = "first" | "more" | "refresh";

const NO_ITEMS: readonly ActivityItem[] = [];

export function useTaskActivity({
  taskId,
  clientRef,
}: UseTaskActivityOptions): TaskActivityState {
  const ranges = useActivityRanges();
  const initialCached = (() => {
    if (taskId === null) return null;
    const entry = ranges?.get(activityCacheKey(taskId)) ?? null;
    return entry !== null && entry.client === clientRef.current ? entry : null;
  })();
  const [loaded, setLoaded] = useState<LoadedActivity | null>(initialCached);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tokenRef = useRef(0);
  const mountedRef = useRef(true);
  /** The render-current Task, so a stale response is fenced before effects run. */
  const currentTaskRef = useRef<string | null>(taskId);
  currentTaskRef.current = taskId;
  /** The latest committed range, readable without capturing stale state. */
  const loadedRef = useRef<LoadedActivity | null>(initialCached);
  /** The mode whose read failed, so Retry repeats exactly that read. */
  const failedModeRef = useRef<LoadMode | null>(null);
  /** Aborts the previous Activity read when a newer one supersedes it. */
  const abortRef = useRef<AbortController | null>(null);
  /** Mode of the read currently owning `abortRef`. */
  const activeModeRef = useRef<LoadMode | null>(null);
  /** A refresh that arrived while another refresh was in flight runs once afterwards. */
  const pendingRefreshRef = useRef(false);
  const loadRef = useRef<(mode: LoadMode) => Promise<void>>(async () => undefined);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (abortRef.current !== null) {
        abortRef.current.abort();
        abortRef.current = null;
        // An effect replay must not coalesce into the cancelled refresh.
        activeModeRef.current = null;
        pendingRefreshRef.current = false;
        setLoading(false);
        setLoadingMore(false);
      }
    };
  }, []);

  const commit = useCallback((next: LoadedActivity | null) => {
    const previous = loadedRef.current;
    // Re-reading an unchanged range yields fresh arrays but the same row objects;
    // keeping the previous range avoids a re-render and a fresh cached snapshot.
    const unchanged = previous !== null && next !== null &&
      previous.taskId === next.taskId && previous.client === next.client &&
      previous.nextAfter === next.nextAfter && previous.hasMore === next.hasMore &&
      previous.items.length === next.items.length &&
      previous.items.every((item, index) => item === next.items[index]);
    const committed = unchanged ? previous : next;
    loadedRef.current = committed;
    if (committed !== null && ranges) cacheActivity(ranges, committed);
    setLoaded(committed);
  }, [ranges]);

  /** A cached range, but only when the live session client produced it. */
  const cachedFor = useCallback(
    (id: string | null): LoadedActivity | null => {
      if (id === null) return null;
      const entry = ranges?.get(activityCacheKey(id)) ?? null;
      return entry !== null && entry.client === clientRef.current ? entry : null;
    },
    [clientRef, ranges],
  );

  const load = useCallback(
    async (mode: LoadMode): Promise<void> => {
      const client = clientRef.current;
      const requestTaskId = taskId;
      // A queued sentinel callback can outlive its reader or selection.
      if (!mountedRef.current || requestTaskId !== currentTaskRef.current || requestTaskId === null || client === null) {
        return;
      }
      const previous = loadedRef.current;
      // A callback can run before the selection reset effect.
      const usablePrevious = previous?.client === client && previous.taskId === requestTaskId ? previous : null;
      if (mode === "more" && (usablePrevious === null || usablePrevious.nextAfter === null)) {
        return;
      }
      // Bursts of hints during a refresh coalesce into one trailing refresh rather than
      // aborting and restarting the network read on every frame.
      if (mode === "refresh" && activeModeRef.current === "refresh") {
        pendingRefreshRef.current = true;
        return;
      }

      const token = ++tokenRef.current;
      // A newer read supersedes the previous one; abort its network work.
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      activeModeRef.current = mode;
      const isCurrent = () =>
        mountedRef.current &&
        tokenRef.current === token &&
        clientRef.current === client &&
        currentTaskRef.current === requestTaskId;

      // The read is starting now, so no placeholder is needed any more: the
      // `loading` state carries it from here.
      if (mode === "more") {
        setLoadingMore(true);
      } else if (usablePrevious === null || usablePrevious.items.length === 0) {
        // A burst-driven refresh of an already visible range stays silent.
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
            controller.signal,
          );
          next = {
            taskId: requestTaskId,
            client,
            items: mergeItems(usablePrevious.items, page.items),
            nextAfter: page.nextSeq,
            hasMore: page.truncated,
          };
        } else {
          next = await readLoadedRange(client, requestTaskId, usablePrevious, controller.signal);
        }
        if (!isCurrent()) {
          return;
        }
        commit(next);
      } catch (loadError) {
        if (isAbortError(loadError)) {
          return;
        }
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
        if (abortRef.current === controller) {
          abortRef.current = null;
          activeModeRef.current = null;
        }
        if (isCurrent()) {
          setLoading(false);
          setLoadingMore(false);
        }
        // Only a read with no newer owner consumes the trailing refresh; a read that
        // superseded an in-flight one leaves the request for its own completion.
        if (
          abortRef.current === null &&
          pendingRefreshRef.current &&
          clientRef.current === client &&
          currentTaskRef.current === requestTaskId
        ) {
          pendingRefreshRef.current = false;
          void loadRef.current("refresh");
        }
      }
    },
    [clientRef, commit, taskId],
  );
  loadRef.current = load;

  /**
   * A new selection starts empty; the tab body decides when to read it.
   *
   * The reset runs once per Task id, not once per effect
   * invocation: React's development double-invoke would otherwise bump
   * `tokenRef` after the first read had started, invalidating its commit while
   * `useActivityAutoRead` (which marks the attempt as seen) never retries — the
   * tab then stayed on "Loading Activity…" forever.
   */
  const resetForRef = useRef<{ client: HubClient | null; taskId: string | null } | null>(null);
  const currentClient = clientRef.current;
  useEffect(() => {
    if (resetForRef.current?.client === currentClient && resetForRef.current?.taskId === taskId) {
      return;
    }
    resetForRef.current = { client: currentClient, taskId };
    abortRef.current?.abort();
    abortRef.current = null;
    activeModeRef.current = null;
    pendingRefreshRef.current = false;
    tokenRef.current += 1;
    failedModeRef.current = null;
    commit(taskId === null ? null : cachedFor(taskId));
    setLoading(false);
    setLoadingMore(false);
    setError(null);
  }, [cachedFor, commit, currentClient, taskId]);

  const loadMore = useCallback(() => load("more"), [load]);
  const retry = useCallback(
    (mode?: "refresh") => load(mode ?? failedModeRef.current ?? (loadedRef.current === null ? "first" : "refresh")),
    [load],
  );

  const current =
    loaded !== null &&
    loaded.taskId === taskId &&
    loaded.client === clientRef.current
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

  const items = current?.items ?? NO_ITEMS;
  const hasMore = current?.hasMore ?? false;
  // A fresh object every render would re-render the memoized Activity timeline even
  // when every field is unchanged; keep the state identity stable between commits.
  return useMemo(
    () => ({ items, loading, loadingMore, error, hasMore, loadMore, retry, awaitingFirstPage }),
    [items, loading, loadingMore, error, hasMore, loadMore, retry, awaitingFirstPage],
  );
}
