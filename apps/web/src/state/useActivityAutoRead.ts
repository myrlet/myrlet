/**
 * Decide when an open Activity tab re-reads its lazy range.
 *
 * The tab reads on open, when its Task's `activityCount` changes, or when a
 * `task.activity` hint names it. A hint that arrives while another tab is open
 * is kept and applied when Activity becomes visible again. Nothing polls.
 */

import { useEffect, useRef } from "react";

import type { ActivityHint, TaskActivityState } from "./useTaskActivity";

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
  const { retry, items, loading, loadingMore, awaitingFirstPage } = state;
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
    if (!taskChanged && !countChanged && !revisionChanged && !awaitingFirstPage) {
      return;
    }
    seenRef.current = {
      taskId,
      count: activityCount,
      revision: relevantRevision ?? (taskChanged ? 0 : seen.revision),
    };
    void retry("refresh");
  }, [
    active,
    activityCount,
    awaitingFirstPage,
    hint,
    items.length,
    loading,
    loadingMore,
    retry,
    taskId,
  ]);
}
