/**
 * Read-only Activity timeline for one Task.
 *
 * The Hub stores one row per `(taskId, seq)` and never carries item bodies on the
 * Task record; pages come from `GET /v1/tasks/{id}/activity?after=&limit=`. A
 * page load is fenced to the selected Task and the live Hub session, so a late
 * page for an abandoned selection or a replaced session never commits. Tool
 * input/output are shown verbatim (the Hub does not redact them) but bounded to a
 * short preview so the timeline stays scannable.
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
  readonly retry: () => Promise<void>;
}

interface UseTaskActivityOptions {
  readonly taskId: string | null;
  /** Total count from the Task record; changing it invalidates a loaded page. */
  readonly activityCount: number;
  readonly clientRef: RefObject<HubClient | null>;
}

/** One Activity page plus the cursor needed to fetch the next. */
interface LoadedActivity {
  readonly taskId: string;
  readonly count: number;
  readonly items: ActivityItem[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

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

export function useTaskActivity({
  taskId,
  activityCount,
  clientRef,
}: UseTaskActivityOptions): TaskActivityState {
  const [loaded, setLoaded] = useState<LoadedActivity | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tokenRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const load = useCallback(
    async (mode: "first" | "more"): Promise<void> => {
      const client = clientRef.current;
      if (taskId === null || client === null) {
        return;
      }
      const token = ++tokenRef.current;
      const after = mode === "more" ? (loaded?.nextAfter ?? null) : null;
      if (mode === "first") {
        setLoading(true);
      } else {
        setLoadingMore(true);
      }
      setError(null);
      try {
        const page: TaskActivityResponse = await client.getTaskActivity(
          taskId,
          after,
          PAGE_SIZE,
        );
        if (!mountedRef.current || tokenRef.current !== token || clientRef.current !== client) {
          return;
        }
        setLoaded((current) => ({
          taskId,
          count: activityCount,
          items:
            mode === "more" && current !== null && current.taskId === taskId
              ? mergeItems(current.items, page.items)
              : page.items,
          nextAfter: page.nextSeq ?? null,
          hasMore: page.truncated,
        }));
      } catch (loadError) {
        if (!mountedRef.current || tokenRef.current !== token) {
          return;
        }
        setError(
          loadError instanceof Error
            ? loadError.message
            : "The Activity timeline could not be loaded.",
        );
      } finally {
        if (mountedRef.current && tokenRef.current === token) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [activityCount, clientRef, loaded?.nextAfter, taskId],
  );

  // A new selection starts empty; the tab body decides when to read it.
  useEffect(() => {
    tokenRef.current += 1;
    setLoaded(null);
    setLoading(false);
    setLoadingMore(false);
    setError(null);
  }, [taskId]);

  const loadMore = useCallback(() => load("more"), [load]);
  const retry = useCallback(() => load(loaded === null ? "first" : "more"), [load, loaded]);

  const current = loaded !== null && loaded.taskId === taskId ? loaded : null;

  return {
    items: current?.items ?? [],
    loading,
    loadingMore,
    error,
    hasMore: current?.hasMore ?? false,
    loadMore,
    retry,
  };
}

/**
 * Fetch the first page for a Task when the Activity tab is first opened, and
 * again when the Task's `activityCount` grows. Never re-reads on every render.
 */
export function useFirstActivityPage(
  state: TaskActivityState,
  options: {
    readonly taskId: string;
    readonly activityCount: number;
    readonly active: boolean;
  },
): void {
  const loadedForRef = useRef<string | null>(null);
  const loadedCountRef = useRef<number>(-1);
  const { retry } = state;

  useEffect(() => {
    if (!options.active) {
      return;
    }
    if (
      loadedForRef.current === options.taskId &&
      loadedCountRef.current === options.activityCount
    ) {
      return;
    }
    loadedForRef.current = options.taskId;
    loadedCountRef.current = options.activityCount;
    void retry();
  }, [options.active, options.activityCount, options.taskId, retry]);
}
