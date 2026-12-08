/**
 * Descendant projections of the Hub-owned `subtree` summary.
 *
 * `subtree` always includes the Task itself. Screens that talk about children
 * or descendants must subtract the Task's own status bucket so the Task can
 * never be presented as its own unfinished child.
 */

import type { SubtreeCounts, TaskStatus } from "../api/types";

/** One Task counted in its own status bucket, clamped for a torn read. */
function withoutSelf(count: number): number {
  return Math.max(0, count - 1);
}

export function descendantCounts(subtree: SubtreeCounts, status: TaskStatus): SubtreeCounts {
  return {
    total: withoutSelf(subtree.total),
    draft: status === "draft" ? withoutSelf(subtree.draft) : subtree.draft,
    held: status === "held" ? withoutSelf(subtree.held) : subtree.held,
    queued: status === "queued" ? withoutSelf(subtree.queued) : subtree.queued,
    dispatched: status === "dispatched" ? withoutSelf(subtree.dispatched) : subtree.dispatched,
    finished: status === "finished" ? withoutSelf(subtree.finished) : subtree.finished,
    cancelled: status === "cancelled" ? withoutSelf(subtree.cancelled) : subtree.cancelled,
  };
}

/** Descendants in the three execution-pending states (drafts are not started work). */
export function descendantUnfinishedCount(subtree: SubtreeCounts, status: TaskStatus): number {
  const descendants = descendantCounts(subtree, status);
  return descendants.held + descendants.queued + descendants.dispatched;
}
