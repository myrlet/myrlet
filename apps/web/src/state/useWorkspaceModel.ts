/**
 * Derived workspace model: scope, filters, outline rows, and display indexes.
 *
 * Pure projections from the Snapshot plus local view choices. The authenticated
 * shell composes this with navigation; no Hub write happens here.
 */

import { useCallback, useMemo, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, Space, TaskRecord, WorkerRecord } from "../api/types";
import { buildTaskContextIndex } from "../model/taskContext";
import { taskDisplayTitle } from "../model/taskDisplay";
import { isWorkerOnline } from "../model/workerPresence";
import { useTaskFilters } from "./useTaskFilters";
import { useTaskSpaces } from "./useTaskSpaces";
import { useCancelReasons } from "./useCancelReasons";
import { useWorkspaceOutline } from "./useWorkspaceOutline";
import type { ConnectionStatus } from "./useHub";

export function useWorkspaceModel({
  tasks,
  workers,
  catalog,
  selectedTaskId,
  selectedTask,
  clientRef,
  connection,
}: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly catalog: readonly Space[] | null;
  readonly selectedTaskId: string | null;
  readonly selectedTask?: TaskRecord | null;
  readonly clientRef: RefObject<HubClient | null>;
  readonly connection: ConnectionStatus;
}) {
  const {
    spaces,
    spaceIdByTaskId,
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
    showArchived,
    toggleShowArchived,
    archivedCount,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    perspectiveCounts,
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
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(focusOutlineTasks, currentSpace, selection, sort);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old Space's filter applied to unfamiliar Tasks. */
  const changeSpace = useCallback(
    (space: string) => {
      clearStatuses();
      setSpace(space);
    },
    [clearStatuses, setSpace],
  );
  const clearFilter = useCallback(() => {
    clearStatuses();
  }, [clearStatuses]);

  /* A Task hidden by the current view can never stay selected. */
  const visibleTaskIds = useMemo(
    () => new Set(visibleTasks.map((task) => task.id)),
    [visibleTasks],
  );

  /** Snapshot facts for the selected Task, used while its detail read is pending. */
  const selectedSummary = useMemo(
    () => tasks.find((task) => task.id === selectedTaskId) ?? null,
    [selectedTaskId, tasks],
  );

  /* A Worker's tasks are one quick filter away from the Workers drawer. */
  const focusWorker = useMemo(
    () =>
      focusWorkerId === null
        ? null
        : workers.find((worker) => worker.workerId === focusWorkerId) ?? null,
    [focusWorkerId, workers],
  );
  const focusWorkerTaskCount =
    focusWorkerId === null ? 0 : focusFilteredTasks.length;

  const taskLabels = useMemo(
    () => new Map(tasks.map((task) => [task.id, taskDisplayTitle(task)] as const)),
    [tasks],
  );
  const workerOnline = useMemo(
    () => new Map(workers.map((worker) => [worker.workerId, isWorkerOnline(worker)] as const)),
    [workers],
  );
  const cancelReasonById = useCancelReasons(tasks, clientRef, connection, selectedTask ?? null);
  const taskContextById = useMemo(
    () => buildTaskContextIndex(tasks, cancelReasonById),
    [cancelReasonById, tasks],
  );
  const selectedAncestorIds = useMemo(() => {
    const result = new Set<string>();
    if (selectedTaskId === null) return result;
    const byId = new Map(tasks.map((task) => [task.id, task] as const));
    let current = byId.get(selectedTaskId)?.parentTaskId ?? null;
    while (current !== null && !result.has(current)) {
      result.add(current);
      current = byId.get(current)?.parentTaskId ?? null;
    }
    return result;
  }, [selectedTaskId, tasks]);

  return {
    tasks,
    workers,
    spaces,
    spaceIdByTaskId,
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
    showArchived,
    toggleShowArchived,
    archivedCount,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    perspectiveCounts,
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
    visibleTaskIds,
    selectedSummary,
    focusWorker,
    focusWorkerTaskCount,
    taskLabels,
    workerOnline,
    taskContextById,
    selectedAncestorIds,
  };
}
