/**
 * Activity range merging and the session-scoped cache.
 *
 * Pure data logic: no React. The cache is tagged with the session client so a
 * new Hub session can never show the previous one's timeline for a reused Task
 * ID. The workspace owns the map and releases it on unmount.
 */

import type { HubClient } from "../api/client";
import type { ActivityItem, TaskActivityResponse } from "../api/types";

export const PAGE_SIZE = 200;

/** One Activity range plus the cursor needed to fetch the next page. */
export interface LoadedActivity {
  readonly taskId: string;
  /** The session client that produced the range; a new session never inherits it. */
  readonly client: HubClient;
  /** A round-filtered range; absent for the full Task timeline. */
  readonly round?: number | null;
  readonly items: ActivityItem[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

/** Cache key: a round-filtered range never shares a Task's full timeline slot. */
export function activityCacheKey(taskId: string, round?: number | null): string {
  return round == null ? taskId : `${taskId}#round:${round}`;
}

/** Cap the cache so a long session cannot hold every Task ever inspected. */
const ACTIVITY_CACHE_LIMIT = 64;

export function cacheActivity(activityCache: Map<string, LoadedActivity>, next: LoadedActivity): void {
  activityCache.set(activityCacheKey(next.taskId, next.round), next);
  if (activityCache.size > ACTIVITY_CACHE_LIMIT) {
    const oldest = activityCache.keys().next().value;
    if (oldest !== undefined && oldest !== activityCacheKey(next.taskId, next.round)) {
      activityCache.delete(oldest);
    }
  }
}

export function mergeItems(
  current: readonly ActivityItem[],
  incoming: readonly ActivityItem[],
): ActivityItem[] {
  const bySeq = new Map<number, ActivityItem>();
  for (const item of current) {
    bySeq.set(item.seq, item);
  }
  for (const item of incoming) {
    bySeq.set(item.seq, item);
  }
  return Array.from(bySeq.values()).sort((left, right) => left.seq - right.seq);
}

/** Refresh the visible sequence range from the beginning. A byte-limited page can
 * contain a single item, and late arrivals may fill earlier gaps. Stop at the
 * previous high-water mark, allowing one more page when following the live end. */
export async function readLoadedRange(
  client: HubClient,
  taskId: string,
  previous: LoadedActivity | null,
  round?: number | null,
  signal?: AbortSignal,
): Promise<LoadedActivity> {
  const through = previous?.items.at(-1)?.seq;
  const items: ActivityItem[] = [];
  let after: number | null = null;
  let extending = through === undefined;
  while (true) {
    const page: TaskActivityResponse = await client.getTaskActivity(taskId, after, PAGE_SIZE, signal, round);
    const next = page.nextSeq;
    if (page.truncated && (next === null || next <= (after ?? -1))) {
      throw new Error("The Activity page did not advance.");
    }
    for (const item of page.items) {
      if (previous?.hasMore && through !== undefined && item.seq > through) {
        return { client, taskId, round, items, nextAfter: through, hasMore: true };
      }
      items.push(item);
    }
    if (!page.truncated || next === null || extending || (previous?.hasMore && next === through)) {
      return { client, taskId, round, items, nextAfter: next, hasMore: page.truncated };
    }
    extending = through !== undefined && next >= through;
    after = next;
  }
}
