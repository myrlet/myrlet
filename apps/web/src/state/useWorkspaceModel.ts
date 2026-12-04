/**
 * Derived workspace model: scope, filters, outline rows, and display indexes.
 *
 * Pure projections from the Snapshot plus local view choices. The authenticated
 * shell composes this with navigation; no Hub write happens here.
 */

import { useCallback, useMemo, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, WorkerRecord, Workspace } from "../api/types";
import { buildTaskContextIndex } from "../model/taskContext";
import { taskDisplayTitle } from "../model/taskDisplay";
import { isWorkerOnline } from "../model/workerPresence";
import { useTaskFilters } from "./useTaskFilters";
import { useTaskWorkspaces } from "./useTaskWorkspaces";
import { useCancelReasons } from "./useCancelReasons";
import { useWorkspaceOutline } from "./useWorkspaceOutline";
import type { ConnectionStatus } from "./useHub";

export function useWorkspaceModel({
  tasks,
  workers,
  catalog,
  selectedTaskId,
  clientRef,
  connection,
}: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly catalog: readonly Workspace[] | null;
  readonly selectedTaskId: string | null;
  readonly clientRef: RefObject<HubClient | null>;
  readonly connection: ConnectionStatus;
}) {
  const {
    workspaces,
    workspaceIdByTaskId,
    currentWorkspace,
    setWorkspace,
    scopedTasks,
  } = useTaskWorkspaces(tasks, catalog);

  const filters = useTaskFilters(scopedTasks);
  const {
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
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
  const focusFilteredTasks = useMemo(
    () =>
      focusWorkerId === null
        ? visibleTasks
        : visibleTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, visibleTasks],
  );
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(focusFilteredTasks, currentWorkspace, selection, sort);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old workspace's filter applied to unfamiliar Tasks. */
  const changeWorkspace = useCallback(
    (workspace: string) => {
      clearStatuses();
      setWorkspace(workspace);
    },
    [clearStatuses, setWorkspace],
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
  const cancelReasonById = useCancelReasons(tasks, clientRef, connection);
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
    workspaces,
    workspaceIdByTaskId,
    currentWorkspace,
    setWorkspace,
    scopedTasks,
    allTasksCount: tasks.length,
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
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
    changeWorkspace,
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
