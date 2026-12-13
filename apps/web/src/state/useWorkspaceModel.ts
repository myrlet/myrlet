/**
 * Derived workspace model: scope, filters, outline rows, and display indexes.
 *
 * Pure projections from the Snapshot plus local view choices. The authenticated
 * shell composes this with navigation; no Hub write happens here.
 */

import { useCallback, useMemo, useState } from "react";

import type { SnapshotTaskSummary, Space, WorkerRecord } from "../api/types";
import { partitionTopologyTasks } from "../model/topologyPartition";
import { isTaskArchived } from "../model/taskFilters";
import { useTaskFilters } from "./useTaskFilters";
import { useTaskSpaces } from "./useTaskSpaces";
import { useWorkspaceOutline } from "./useWorkspaceOutline";

export function useWorkspaceModel({
  tasks,
  workers,
  catalog,
}: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly catalog: readonly Space[] | null;
}) {
  const {
    spaces,
    currentSpace,
    setSpace,
    scopedTasks,
  } = useTaskSpaces(tasks, catalog);

  const filters = useTaskFilters(scopedTasks);
  const {
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    activeCount,
  } = filters;

  const filterActive = statuses.size > 0 || perspective === "active";
  const [focusWorkerId, setFocusWorkerId] = useState<string | null>(null);
  /** Matching Tasks (status narrowed): Board dimming, counts, and selection. */
  const focusFilteredTasks = useMemo(
    () =>
      focusWorkerId === null
        ? visibleTasks
        : visibleTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, visibleTasks],
  );
  /**
   * The full scoped set (Worker focus applied, no perspective/status pruning).
   * The List projects this and applies both narrowings itself, so a matching
   * child keeps its ancestors and tree depth instead of becoming a root.
   */
  const focusOutlineTasks = useMemo(
    () =>
      focusWorkerId === null
        ? scopedTasks
        : scopedTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, scopedTasks],
  );
  // Partition before narrowing by status. A filter must not sever an edge and
  // silently move the matching terminal endpoint into History.
  const topology = useMemo(() => partitionTopologyTasks(
    focusWorkerId === null ? perspectiveTasks : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
  ), [perspectiveTasks, focusWorkerId]);
  const canvasCounts = useMemo(() => {
    const counts = { draft: 0, held: 0, queued: 0, dispatched: 0, finished: 0, cancelled: 0 };
    for (const task of topology.canvasTasks) counts[task.status]++;
    return counts;
  }, [topology]);
  // A space containing only archived tasks should still be readable on first entry.
  const archiveOnly = archivedCount > 0 && archivedCount === scopedTasks.length;
  const [listChoice, setListChoice] = useState<boolean | null>(null);
  const includeListArchived = listChoice ?? archiveOnly;
  const listArchivedCount = focusFilteredTasks.filter(isTaskArchived).length;
  const outlineTasks = useMemo(() => includeListArchived ? focusOutlineTasks : focusOutlineTasks.filter((task) => !isTaskArchived(task)),
    [focusOutlineTasks, includeListArchived]);
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(outlineTasks, currentSpace, selection, sort);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old Space's filter applied to unfamiliar Tasks. */
  const changeSpace = useCallback(
    (space: string) => {
      clearStatuses();
      setListChoice(null);
      setSpace(space);
    },
    [clearStatuses, setSpace],
  );
  const clearFilter = useCallback(() => {
    clearStatuses();
  }, [clearStatuses]);

  /* A Worker's tasks are one quick filter away from the Workers workbench. */
  const focusWorker = useMemo(
    () =>
      focusWorkerId === null
        ? null
        : workers.find((worker) => worker.workerId === focusWorkerId) ?? null,
    [focusWorkerId, workers],
  );
  const focusWorkerTaskCount =
    focusWorkerId === null ? 0 : focusFilteredTasks.length;

  return {
    tasks,
    workers,
    spaces,
    currentSpace,
    setSpace,
    scopedTasks,
    allTasksCount: tasks.length,
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    topology,
    canvasCounts,
    listArchivedCount,
    includeListArchived,
    archiveOnly,
    setIncludeListArchived: setListChoice,
    activeCount,
    filterActive,
    focusWorkerId,
    setFocusWorkerId,
    focusFilteredTasks,
    rows,
    allExpanded,
    hasTreeRows,
    toggleExpand,
    toggleExpandAll,
    changeSpace,
    clearFilter,
    focusWorker,
    focusWorkerTaskCount,
  };
}
