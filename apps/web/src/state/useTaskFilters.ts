/**
 * Workspace filter state for the unified control bar.
 *
 * Owns the perspective (All / Active), the multi-select status set, and the
 * List sort. The derived Task list and status counts are pure projections from
 * `model/taskFilters`, so the board, list, and Filter popover all read the same set.
 *
 * The perspective is the primary switch: `all` is the default so a first visit
 * states the full loaded set; `active` narrows to the three moving execution
 * states and unfinished coordination groups.
 * Every change is explicit; nothing is inferred from Task outcomes.
 */

import { useCallback, useMemo, useState } from "react";

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import {
  ACTIVE_STATUSES,
  EMPTY_STATUSES,
  filterTasks,
  isTaskActive,
  isTaskArchived,
  toggleStatus,
  type TaskFilterSelection,
  type TaskPerspective,
  type TaskSort,
} from "../model/taskFilters";

const LIST_SORT: TaskSort = { key: "status", direction: "asc" };

export function useTaskFilters(tasks: readonly SnapshotTaskSummary[]) {
  const [perspective, setPerspectiveState] = useState<TaskPerspective>("all");
  const [statuses, setStatusesState] = useState<ReadonlySet<TaskStatus>>(EMPTY_STATUSES);

  const selection = useMemo<TaskFilterSelection>(
    () => ({ perspective, statuses }),
    [perspective, statuses],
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
   * The same perspective without the status narrowing. Dim mode lays these out
   * so a status filter can mute the excluded cards in place instead of dropping
   * them and moving everything else.
   */
  const perspectiveTasks = useMemo(
    () => filterTasks(tasks, { perspective, statuses: EMPTY_STATUSES }),
    [tasks, perspective],
  );

  const activeCount = useMemo(
    () => tasks.filter(isTaskActive).length,
    [tasks],
  );

  const archivedCount = useMemo(
    () => tasks.filter((task) => isTaskArchived(task)).length,
    [tasks],
  );

  return {
    perspective,
    setPerspective,
    statuses,
    toggleStatus: toggle,
    clearStatuses,
    archivedCount,
    sort: LIST_SORT,
    selection,
    visibleTasks,
    perspectiveTasks,
    activeCount,
  };
}
