/**
 * Derived workspace model: scope, filters, outline rows, and display indexes.
 *
 * Pure projections from the Snapshot plus local view choices. The authenticated
 * shell composes this with navigation; no Hub write happens here.
 */

import { useCallback, useMemo, useState } from "react";

import type { SnapshotTaskSummary, Space, WorkerRecord } from "../api/types";
import { partitionTopologyTasks } from "../model/topologyPartition";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { countStatuses } from "../model/taskIndex";
import { isTaskArchived } from "../model/taskFilters";
import { workerLabel } from "../model/workerPresence";
import { useTaskFilters } from "./useTaskFilters";
import { useWorkspaceStore } from "./useWorkspaceStore";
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
  const { spaces, currentSpace, setSpace, scopedTasks } = useTaskSpaces(tasks, catalog);

  const graph = useMemo(() => buildTaskRelationIndex(tasks), [tasks]);
  // Apply Worker scope once, before computing any counts or perspectives.
  const [focusWorkerId, setFocusWorkerId] = useState<string | null>(null);
  const workerTasks = useMemo(
    () => focusWorkerId === null ? scopedTasks : scopedTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, scopedTasks],
  );
  const filters = useTaskFilters(workerTasks);
  const {
    perspective,
    setPerspective,
    statuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    selection,
    visibleTasks,
    perspectiveTasks,
    activeCount,
  } = filters;

  const filterActive = statuses.size > 0 || perspective === "active";
  // Partition before narrowing by status so terminal endpoints stay on the canvas.
  const topology = useMemo(() => partitionTopologyTasks(perspectiveTasks), [perspectiveTasks]);
  const canvasCounts = useMemo(() => countStatuses(topology.canvasTasks), [topology]);
  // A space containing only archived tasks should still be readable on first entry.
  const archiveOnly = archivedCount > 0 && archivedCount === workerTasks.length;
  const [listChoice, setListChoice] = useState<boolean | null>(null);
  const includeListArchived = listChoice ?? archiveOnly;
  const listArchivedCount = visibleTasks.filter(isTaskArchived).length;
  const outlineTasks = useMemo(
    () => (includeListArchived ? workerTasks : workerTasks.filter((task) => !isTaskArchived(task))),
    [workerTasks, includeListArchived],
  );
  const { rows, getSearchRows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } = useWorkspaceOutline(
    outlineTasks,
    currentSpace,
    selection,
  );

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old Space's filter applied to unfamiliar Tasks. */
  const changeSpace = useCallback(
    (space: string) => {
      if (space !== currentSpace) {
        useWorkspaceStore.getState().clearLocation();
        setFocusWorkerId(null);
      }
      clearStatuses();
      setListChoice(null);
      setSpace(space);
    },
    [clearStatuses, currentSpace, setSpace],
  );

  /* A Worker's tasks are one quick filter away from the Workers workbench. */
  const focusWorker = useMemo(
    () => (focusWorkerId === null ? null : (workers.find((worker) => worker.workerId === focusWorkerId) ?? null)),
    [focusWorkerId, workers],
  );
  const focusWorkerName = focusWorkerId === null ? null : focusWorker ? workerLabel(focusWorker) : "Unknown worker";

  return useMemo(
    () => ({
      graph,
      workers,
      spaces,
      currentSpace,
      setSpace,
      scopedTasks,
      allTasksCount: tasks.length,
      perspective,
      setPerspective,
      statuses,
      toggleStatus,
      clearStatuses,
      archivedCount,
      visibleTasks,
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
      rows,
      getSearchRows,
      allExpanded,
      hasTreeRows,
      toggleExpand,
      toggleExpandAll,
      changeSpace,
      clearFilter: clearStatuses,
      focusWorkerName,
    }),
    [
      graph,
      workers,
      spaces,
      currentSpace,
      setSpace,
      scopedTasks,
      tasks.length,
      perspective,
      setPerspective,
      statuses,
      toggleStatus,
      clearStatuses,
      archivedCount,
      visibleTasks,
      topology,
      canvasCounts,
      listArchivedCount,
      includeListArchived,
      archiveOnly,
      activeCount,
      filterActive,
      focusWorkerId,
      rows,
      getSearchRows,
      allExpanded,
      hasTreeRows,
      toggleExpand,
      toggleExpandAll,
      changeSpace,
      focusWorkerName,
    ],
  );
}
