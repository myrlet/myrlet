/**
 * Workspace selection and navigation.
 *
 * Owns the reveal/jump/return paths shared by the List, Board, Inspector,
 * Worker slots, and the command palette. It never reads or writes Hub state
 * directly beyond the selected Task; scope and filter setters are supplied by
 * the workspace so the navigation rules stay in one place.
 */

import { useCallback, useState } from "react";

import type { AtlasView } from "../components/workAtlasLayout";
import type { TaskStatus } from "../api/types";
import type { TaskPerspective } from "../model/taskFilters";
import { ALL_TASKS } from "../model/taskSpaces";
import type { WorkspaceMode } from "../model/workspaceMode";
import type { useInspectorPanel } from "./useInspectorPanel";

interface TaskReturnSnapshot {
  readonly camera: AtlasView | null;
  readonly taskId: string;
  readonly space: string | null;
  readonly perspective: TaskPerspective;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly focusWorkerId: string | null;
  readonly mode: WorkspaceMode;
}

export function useWorkspaceNavigation({
  captureCamera,
  selectedTaskId,
  selectTask,
  inspector,
  currentSpace,
  spaceIdByTaskId,
  changeSpace,
  setSpace,
  clearStatuses,
  setPerspective,
  setStatuses,
  setFocusWorkerId,
  setMode,
  setWorkersOpen,
  focusWorkerId,
  perspective,
  statuses,
  visibleTaskIds,
  mode,
  allExpanded,
  toggleExpandAll,
}: {
  readonly captureCamera: () => AtlasView | null;
  readonly selectedTaskId: string | null;
  readonly selectTask: (taskId: string | null) => Promise<void>;
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly currentSpace: string | null;
  readonly spaceIdByTaskId: ReadonlyMap<string, string>;
  readonly changeSpace: (space: string) => void;
  readonly setSpace: (space: string) => void;
  readonly clearStatuses: () => void;
  readonly setPerspective: (perspective: TaskPerspective) => void;
  readonly setStatuses: (statuses: ReadonlySet<TaskStatus>) => void;
  readonly setFocusWorkerId: (workerId: string | null) => void;
  readonly setMode: (mode: WorkspaceMode) => void;
  readonly setWorkersOpen: (open: boolean) => void;
  readonly focusWorkerId: string | null;
  readonly perspective: TaskPerspective;
  readonly statuses: ReadonlySet<TaskStatus>;
  /** Tasks visible under the current Space, perspective, and status filters. */
  readonly visibleTaskIds: ReadonlySet<string>;
  readonly mode: WorkspaceMode;
  readonly allExpanded: boolean;
  readonly toggleExpandAll: () => void;
}) {
  /** One Task the canvas should fly to, consumed after the flight. */
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  const [returnView, setReturnView] = useState<AtlasView | null>(null);
  const [historyTaskId, setHistoryTaskId] = useState<string | null>(null);
  const [returns, setReturns] = useState<readonly TaskReturnSnapshot[]>([]);
  const taskReturn = returns[returns.length - 1] ?? null;

  /**
   * Selecting a Task reveals its detail in the Inspector and never moves the
   * Space scope: an operator browsing `All Tasks` keeps that context.
   */
  const revealTask = useCallback(
    (taskId: string) => {
      inspector.reveal();
      void selectTask(taskId);
    },
    [selectTask, inspector.reveal],
  );

  /**
   * A jump is an explicit request to see its target. When the target is already
   * visible under the current narrowing, reveal it in place and keep the
   * operator's filters; otherwise widen the scope first so it cannot open hidden.
   */
  const jumpToTask = useCallback(
    (taskId: string, flyToCanvas = true) => {
      if (!visibleTaskIds.has(taskId)) {
        const spaceId = spaceIdByTaskId.get(taskId);
        if (spaceId !== undefined && currentSpace !== ALL_TASKS && spaceId !== currentSpace) {
          changeSpace(spaceId);
        }
        /* The target may be hidden by any active narrowing. A jump is an
           explicit request to see it, so clear the filter rather than reopening
           it and letting the hidden-selection rule close it again. */
        clearStatuses();
        setPerspective("all");
        if (focusWorkerId !== null) setFocusWorkerId(null);
      }
      revealTask(taskId);
      /* The canvas consumes this once and animates the camera to the card. */
      setFlyToTaskId(flyToCanvas ? taskId : null);
    },
    [
      clearStatuses,
      currentSpace,
      spaceIdByTaskId,
      focusWorkerId,
      changeSpace,
      revealTask,
      setPerspective,
      setFocusWorkerId,
      visibleTaskIds,
    ],
  );

  const selectTaskFromList = useCallback(
    (taskId: string, fromHistory = false) => {
      setHistoryTaskId(fromHistory ? taskId : null);
      setReturns([]);
      revealTask(taskId);
    },
    [revealTask],
  );

  const openRelatedTask = useCallback(
    (taskId: string) => {
      if (selectedTaskId !== null && taskId !== selectedTaskId) {
        const camera = captureCamera();
        setReturns(stack => [...stack, {
          camera,
          taskId: selectedTaskId,
          space: currentSpace,
          perspective,
          statuses,
          focusWorkerId,
          mode,
        }]);
      }
      /* A related Task that is already visible keeps the current narrowing; the
         return snapshot above still restores it unchanged. */
      if (!visibleTaskIds.has(taskId)) {
        setPerspective("all");
        setStatuses(new Set());
      }
      jumpToTask(taskId);
    },
    [
      captureCamera,
      currentSpace,
      focusWorkerId,
      selectedTaskId,
      jumpToTask,
      mode,
      perspective,
      setPerspective,
      setStatuses,
      statuses,
      visibleTaskIds,
    ],
  );

  const returnToSourceTask = useCallback(() => {
    if (taskReturn === null) return;
    const source = taskReturn;
    setReturns(stack => stack.slice(0, -1));
    setSpace(source.space ?? ALL_TASKS);
    setPerspective(source.perspective);
    setStatuses(new Set(source.statuses));
    setFocusWorkerId(source.focusWorkerId);
    setMode(source.mode);
    inspector.reveal();
    void selectTask(source.taskId);
    setFlyToTaskId(source.camera ? null : source.taskId);
    setReturnView(source.camera);
  }, [
    selectTask,
    inspector.reveal,
    setSpace,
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
      setSpace(ALL_TASKS);
      setMode("list");
      setFocusWorkerId(workerId);
      setWorkersOpen(false);
    },
    [clearStatuses, setSpace, setMode, setPerspective, inspector.close, setFocusWorkerId, setWorkersOpen],
  );

  const locateTaskInList = useCallback(
    (taskId: string) => {
      inspector.close();
      setMode("list");
      if (!allExpanded) toggleExpandAll();
      window.requestAnimationFrame(() => {
        window.requestAnimationFrame(() => {
          const row = document.querySelector<HTMLElement>(
            `.list-panel-row[data-task-id="${taskId}"]`,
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
    setReturns([]);
    setHistoryTaskId(null);
    setReturnView(null);
    inspector.close();
    void selectTask(null);
  }, [inspector.close, selectTask]);

  const selectWorkerFromInspector = useCallback(
    (workerId: string) => {
      if (selectedTaskId !== null) {
        const camera = captureCamera();
        setReturns(stack => [...stack, {
          camera,
          taskId: selectedTaskId,
          space: currentSpace,
          perspective,
          statuses,
          focusWorkerId,
          mode,
        }]);
      }
      focusWorkerTasks(workerId);
    },
    [
      captureCamera,
      currentSpace,
      focusWorkerId,
      focusWorkerTasks,
      mode,
      perspective,
      selectedTaskId,
      statuses,
    ],
  );

  return {
    returnView, setReturnView, historyTaskId,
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
