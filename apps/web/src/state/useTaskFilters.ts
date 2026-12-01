/**
 * Workspace filter state for the unified control bar.
 *
 * Owns the perspective (Active / All), the multi-select status set, the inline
 * query, and the List sort. The derived Task list and status counts are pure
 * projections from `model/taskFilters`, so board, list, palette, and status bar
 * all read the same set.
 *
 * The perspective is the primary switch: `active` means the three moving
 * states, so a fresh visit never starts drowned in terminal history. Every
 * change is explicit; nothing is inferred from Task outcomes.
 */

import { useCallback, useMemo, useState } from "react";

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import {
  ACTIVE_STATUSES,
  EMPTY_STATUSES,
  filterTasks,
  matchesTaskFilters,
  nextSort,
  sortTasks,
  toggleStatus,
  type TaskFilterSelection,
  type TaskPerspective,
  type TaskSort,
  type TaskSortKey,
} from "../model/taskFilters";

export function useTaskFilters(tasks: readonly SnapshotTaskSummary[]) {
  const [perspective, setPerspectiveState] = useState<TaskPerspective>("active");
  const [statuses, setStatusesState] = useState<ReadonlySet<TaskStatus>>(EMPTY_STATUSES);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<TaskSort | null>(null);

  const selection = useMemo<TaskFilterSelection>(
    () => ({ perspective, statuses, query }),
    [perspective, statuses, query],
  );

  /** Switching perspective drops statuses it excludes; the gate is honest. */
  const setPerspective = useCallback((next: TaskPerspective) => {
    setPerspectiveState(next);
    if (next === "active") {
      setStatusesState((current) => {
        if (current.size === 0) {
          return current;
        }
        const kept = new Set([...current].filter((status) => ACTIVE_STATUSES.includes(status)));
        return kept.size === current.size ? current : kept;
      });
    }
  }, []);

  const toggle = useCallback((status: TaskStatus) => {
    setStatusesState((current) => toggleStatus(current, status));
  }, []);

  const clearStatuses = useCallback(() => setStatusesState(EMPTY_STATUSES), []);

  const visibleTasks = useMemo(() => filterTasks(tasks, selection), [tasks, selection]);

  /**
   * The same perspective and query without the status narrowing. Dim mode lays
   * these out so a status filter can mute the excluded cards in place instead
   * of dropping them and moving everything else.
   */
  const perspectiveTasks = useMemo(
    () => filterTasks(tasks, { perspective, statuses: EMPTY_STATUSES, query }),
    [tasks, perspective, query],
  );

  const sortedTasks = useMemo(() => sortTasks(visibleTasks, sort), [visibleTasks, sort]);

  /** Counts inside the perspective, before the status narrowing. */
  const perspectiveCounts = useMemo<Record<TaskStatus, number>>(() => {
    const counts: Record<TaskStatus, number> = {
      held: 0,
      queued: 0,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    };
    for (const task of tasks) {
      if (matchesTaskFilters(task, { ...selection, statuses: EMPTY_STATUSES })) {
        counts[task.status] += 1;
      }
    }
    return counts;
  }, [tasks, selection]);

  const activeCount = useMemo(
    () => tasks.filter((task) => ACTIVE_STATUSES.includes(task.status)).length,
    [tasks],
  );

  const sortByColumn = useCallback((key: TaskSortKey) => {
    setSort((current) => nextSort(current, key));
  }, []);

  const setSortState = useCallback((next: TaskSort | null) => setSort(next), []);

  const clearAll = useCallback(() => {
    setPerspectiveState("active");
    setStatusesState(EMPTY_STATUSES);
    setQuery("");
  }, []);

  return {
    perspective,
    setPerspective,
    statuses,
    setStatuses: setStatusesState,
    toggleStatus: toggle,
    clearStatuses,
    query,
    setQuery,
    sort,
    sortByColumn,
    setSort: setSortState,
    selection,
    visibleTasks,
    perspectiveTasks,
    sortedTasks,
    perspectiveCounts,
    activeCount,
    clearAll,
  };
}
