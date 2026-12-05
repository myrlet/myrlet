/**
 * Activity range merging and the session-scoped cache.
 *
 * Pure data logic: no React. The cache is tagged with the session client so a
 * new Hub session can never show the previous one's timeline for a reused Task
 * ID, and `clearActivityCache()` is called when the session ends.
 */

import type { HubClient } from "../api/client";
import type { ActivityItem, TaskActivityResponse } from "../api/types";

export const PAGE_SIZE = 100;

/** One Activity range plus the cursor needed to fetch the next page. */
export interface LoadedActivity {
  readonly taskId: string;
  /** The session client that produced the range; a new session never inherits it. */
  readonly client: HubClient;
  readonly items: ActivityItem[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

export const activityCache = new Map<string, LoadedActivity>();

/** Cap the cache so a long session cannot hold every Task ever inspected. */
const ACTIVITY_CACHE_LIMIT = 64;

/** Release every cached timeline; called when the session ends. */
export function clearActivityCache(): void {
  activityCache.clear();
}

export function cacheActivity(next: LoadedActivity): void {
  activityCache.set(next.taskId, next);
  if (activityCache.size > ACTIVITY_CACHE_LIMIT) {
    const oldest = activityCache.keys().next().value;
    if (oldest !== undefined && oldest !== next.taskId) {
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

export function lastSeq(items: readonly ActivityItem[]): number | null {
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
export async function readLoadedRange(
  client: HubClient,
  taskId: string,
  previous: LoadedActivity | null,
  signal?: AbortSignal,
): Promise<LoadedActivity> {
  if (previous === null) {
    const page = await client.getTaskActivity(taskId, null, PAGE_SIZE, signal);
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
      signal,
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
