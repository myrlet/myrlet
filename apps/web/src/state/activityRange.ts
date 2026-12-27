/**
 * Activity range merging and the session-scoped cache.
 *
 * Pure data logic: no React. The cache is tagged with the session client so a
 * new Hub session can never show the previous one's timeline for a reused Task
 * ID. The workspace owns the map and releases it on unmount.
 */

import type { HubClient } from "../api/client";
import type { ActivityItem, TaskActivityResponse } from "../api/types";
import { sameJson } from "./sameJson";

export const PAGE_SIZE = 200;
const MAX_REFRESH_PAGE = 1000;

/** One Activity range plus the cursor needed to fetch the next page. */
export interface LoadedActivity {
  readonly taskId: string;
  /** The session client that produced the range; a new session never inherits it. */
  readonly client: HubClient;
  readonly items: ActivityItem[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

/** Cache key for one Task's Activity timeline. */
export function activityCacheKey(taskId: string): string {
  return taskId;
}

/** Cap the cache so a long session cannot hold every Task ever inspected. */
const ACTIVITY_CACHE_LIMIT = 64;

export function cacheActivity(activityCache: Map<string, LoadedActivity>, next: LoadedActivity): void {
  activityCache.set(activityCacheKey(next.taskId), next);
  if (activityCache.size > ACTIVITY_CACHE_LIMIT) {
    const oldest = activityCache.keys().next().value;
    if (oldest !== undefined && oldest !== activityCacheKey(next.taskId)) {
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
  signal?: AbortSignal,
): Promise<LoadedActivity> {
  const through = previous?.items.at(-1)?.seq;
  const items: ActivityItem[] = [];
  let after: number | null = null;
  let extending = through === undefined;
  let priorIndex = 0;
  while (true) {
    // Batch only already-loaded history. The first read and live extension stay
    // at 200; byte-limited replies still advance by the Hub's actual cursor.
    const remaining = (previous?.items.length ?? 0) - items.length;
    const fullPages = Math.floor(remaining / PAGE_SIZE);
    const limit = Math.min(MAX_REFRESH_PAGE, Math.max(1, fullPages) * PAGE_SIZE);
    const page: TaskActivityResponse = await client.getTaskActivity(taskId, after, limit, signal);
    const next = page.nextSeq;
    if (page.truncated && (next === null || next <= (after ?? -1))) {
      throw new Error("The Activity page did not advance.");
    }
    for (const item of page.items) {
      if (previous?.hasMore && through !== undefined && item.seq > through) {
        return { client, taskId, items, nextAfter: through, hasMore: true };
      }
      // A late arrival may shift every subsequent row. Preserve unchanged row
      // identities for ActivityRow without skipping any same-seq corrections.
      const prior = previous?.items[priorIndex];
      if (prior?.seq === item.seq) priorIndex++;
      items.push(prior?.seq === item.seq && sameJson(prior, item) ? prior : item);
    }
    if (!page.truncated || next === null || extending || (previous?.hasMore && next === through)) {
      return { client, taskId, items, nextAfter: next, hasMore: page.truncated };
    }
    extending = through !== undefined && next >= through;
    after = next;
  }
}
