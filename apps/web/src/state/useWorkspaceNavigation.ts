/**
 * Workspace selection and navigation.
 *
 * Owns the reveal/jump/return paths shared by the List, Board, Inspector,
 * Worker slots, and the command palette. It never reads or writes Hub state
 * directly beyond the selected Task; scope and filter setters are supplied by
 * the workspace so the navigation rules stay in one place.
 */

import { useCallback, useState } from "react";

import type { TaskStatus } from "../api/types";
import type { TaskPerspective } from "../model/taskFilters";
import { ALL_TASKS } from "../model/taskWorkspaces";
import type { WorkspaceMode } from "../model/workspaceMode";
import type { useInspectorPanel } from "./useInspectorPanel";

interface TaskReturnSnapshot {
  readonly taskId: string;
  readonly workspace: string | null;
  readonly perspective: TaskPerspective;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly focusWorkerId: string | null;
  readonly mode: WorkspaceMode;
}

export function useWorkspaceNavigation({
  selectedTaskId,
  selectTask,
  inspector,
  currentWorkspace,
  workspaceIdByTaskId,
  changeWorkspace,
  setWorkspace,
  clearStatuses,
  setPerspective,
  setStatuses,
  setFocusWorkerId,
  setMode,
  setWorkersOpen,
  focusWorkerId,
  perspective,
  statuses,
  mode,
  allExpanded,
  toggleExpandAll,
}: {
  readonly selectedTaskId: string | null;
  readonly selectTask: (taskId: string | null) => Promise<void>;
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly currentWorkspace: string | null;
  readonly workspaceIdByTaskId: ReadonlyMap<string, string>;
  readonly changeWorkspace: (workspace: string) => void;
  readonly setWorkspace: (workspace: string) => void;
  readonly clearStatuses: () => void;
  readonly setPerspective: (perspective: TaskPerspective) => void;
  readonly setStatuses: (statuses: ReadonlySet<TaskStatus>) => void;
  readonly setFocusWorkerId: (workerId: string | null) => void;
  readonly setMode: (mode: WorkspaceMode) => void;
  readonly setWorkersOpen: (open: boolean) => void;
  readonly focusWorkerId: string | null;
  readonly perspective: TaskPerspective;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly mode: WorkspaceMode;
  readonly allExpanded: boolean;
  readonly toggleExpandAll: () => void;
}) {
  /** One Task the canvas should fly to, consumed after the flight. */
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  const [taskReturn, setTaskReturn] = useState<TaskReturnSnapshot | null>(null);

  /**
   * Selecting a Task reveals its detail in the Inspector and never moves the
   * workspace scope: an operator browsing `All Tasks` keeps that context.
   */
  const revealTask = useCallback(
    (taskId: string) => {
      inspector.reveal();
      void selectTask(taskId);
    },
    [selectTask, inspector.reveal],
  );

  /**
   * A jump from outside the current scope (a Worker slot or a related Task)
   * has to widen the scope first, or the Task would open hidden. In `All Tasks`
   * that is already true, so nothing changes.
   */
  const jumpToTask = useCallback(
    (taskId: string) => {
      const workspaceId = workspaceIdByTaskId.get(taskId);
      if (workspaceId !== undefined && currentWorkspace !== ALL_TASKS && workspaceId !== currentWorkspace) {
        changeWorkspace(workspaceId);
      }
      /* The target may be hidden by any active narrowing. A jump is an explicit
         request to see it, so clear the filter rather than reopening it and
         letting the hidden-selection rule close it again. */
      clearStatuses();
      setPerspective("all");
      if (focusWorkerId !== null) setFocusWorkerId(null);
      revealTask(taskId);
      /* The canvas consumes this once and animates the camera to the card. */
      setFlyToTaskId(taskId);
    },
    [
      clearStatuses,
      currentWorkspace,
      workspaceIdByTaskId,
      focusWorkerId,
      changeWorkspace,
      revealTask,
      setPerspective,
      setFocusWorkerId,
    ],
  );

  const selectTaskFromList = useCallback(
    (taskId: string) => {
      setTaskReturn(null);
      revealTask(taskId);
    },
    [revealTask],
  );

  const openRelatedTask = useCallback(
    (taskId: string) => {
      if (selectedTaskId !== null && taskId !== selectedTaskId) {
        setTaskReturn({
          taskId: selectedTaskId,
          workspace: currentWorkspace,
          perspective,
          statuses,
          focusWorkerId,
          mode,
        });
      }
      setPerspective("all");
      setStatuses(new Set());
      jumpToTask(taskId);
    },
    [
      currentWorkspace,
      focusWorkerId,
      selectedTaskId,
      jumpToTask,
      mode,
      perspective,
      setPerspective,
      setStatuses,
      statuses,
    ],
  );

  const returnToSourceTask = useCallback(() => {
    if (taskReturn === null) return;
    const source = taskReturn;
    setTaskReturn(null);
    setWorkspace(source.workspace ?? ALL_TASKS);
    setPerspective(source.perspective);
    setStatuses(new Set(source.statuses));
    setFocusWorkerId(source.focusWorkerId);
    setMode(source.mode);
    inspector.reveal();
    void selectTask(source.taskId);
  }, [
    selectTask,
    inspector.reveal,
    setWorkspace,
    setFocusWorkerId,
    setMode,
    setPerspective,
    setStatuses,
    taskReturn,
  ]);

  const focusWorkerTasks = useCallback(
    (workerId: string) => {
      inspector.close();
      clearStatuses();
      setPerspective("all");
      setWorkspace(ALL_TASKS);
      setMode("list");
      setFocusWorkerId(workerId);
      setWorkersOpen(false);
    },
    [clearStatuses, setWorkspace, setMode, setPerspective, inspector.close, setFocusWorkerId, setWorkersOpen],
  );

  const locateTaskInList = useCallback(
    (taskId: string) => {
      inspector.close();
      setMode("list");
      if (!allExpanded) toggleExpandAll();
      window.requestAnimationFrame(() => {
        window.requestAnimationFrame(() => {
          const row = document.querySelector<HTMLElement>(
            `.list-row[data-task-id="${taskId}"]`,
          );
          row?.scrollIntoView({ block: "center" });
          row?.focus();
        });
      });
    },
    [allExpanded, toggleExpandAll, inspector.close, setMode],
  );

  const selectWorkerTask = useCallback(
    (taskId: string) => {
      setWorkersOpen(false);
      jumpToTask(taskId);
    },
    [jumpToTask, setWorkersOpen],
  );

  /** Clearing the selection retracts the Inspector, restoring full-bleed canvas. */
  const clearSelection = useCallback(() => {
    inspector.close();
    void selectTask(null);
  }, [inspector.close, selectTask]);

  const selectWorkerFromInspector = useCallback(
    (workerId: string) => {
      if (selectedTaskId !== null) {
        setTaskReturn({
          taskId: selectedTaskId,
          workspace: currentWorkspace,
          perspective,
          statuses,
          focusWorkerId,
          mode,
        });
      }
      focusWorkerTasks(workerId);
    },
    [
      currentWorkspace,
      focusWorkerId,
      focusWorkerTasks,
      mode,
      perspective,
      selectedTaskId,
      statuses,
    ],
  );

  return {
    flyToTaskId,
    setFlyToTaskId,
    taskReturn,
    revealTask,
    jumpToTask,
    selectTaskFromList,
    openRelatedTask,
    returnToSourceTask,
    focusWorkerTasks,
    locateTaskInList,
    selectWorkerTask,
    clearSelection,
    selectWorkerFromInspector,
  };
}
