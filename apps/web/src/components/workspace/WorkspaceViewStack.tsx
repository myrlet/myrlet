/** The Board, List, and report layers of the workspace surface. */

import type { ReactNode, RefObject } from "react";

import type { useInspectorPanel } from "../../state/useInspectorPanel";
import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import type { WorkspaceHub } from "../../state/workspaceHub";
import type { WorkspaceMode } from "../../model/workspaceMode";
import type { TaskStatus } from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { TaskGraphView } from "../TaskGraphView";
import type { AtlasBoardMeta, TaskGraphControls } from "../TaskGraphView";
import { TaskReportPane } from "../TaskReportPane";
import type { TaskReportView } from "../TaskReportPane";
import { TaskListPanel } from "./TaskListPanel";

export function WorkspaceViewStack({
  hub,
  model,
  nav,
  inspector,
  boardMode,
  reportView,
  workspaceRef,
  atlasRef,
  setAtlasMeta,
  setCanvasIsolated,
  copyText,
  closeReport,
  onCloseListPanel,
  listTriggerRef,
  onToggleInspector,
  onFit,
  children,
}: {
  readonly hub: WorkspaceHub;
  readonly model: ReturnType<typeof useWorkspaceModel>;
  readonly nav: ReturnType<typeof useWorkspaceNavigation>;
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly mode: WorkspaceMode;
  readonly boardMode: boolean;
  readonly reportView: TaskReportView | null;
  readonly tasksTruncated: boolean;
  readonly workspaceRef: RefObject<HTMLDivElement | null>;
  readonly atlasRef: RefObject<TaskGraphControls | null>;
  readonly setAtlasMeta: (meta: AtlasBoardMeta) => void;
  readonly setCanvasIsolated: (isolated: boolean) => void;
  readonly copyText: (label: string, text: string) => void;
  readonly closeReport: () => void;
  readonly onCloseListPanel: () => void;
  readonly listTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly onToggleInspector: () => void;
  readonly onFit: () => void;
  /** Hover card and Inspector, rendered inside the same task surface. */
  readonly children?: ReactNode;
}) {
  const {
    focusWorker,
    focusWorkerId,
    setFocusWorkerId,
    focusFilteredTasks,
    perspectiveTasks,
    workers,
    rows,
    allExpanded,
    hasTreeRows,
    filterActive,
    currentSpace,
    perspective,
    statuses,
    toggleExpand,
    toggleExpandAll,
    taskContextById,
  } = model;
  const tasksStatuses = Array.from(statuses) as TaskStatus[];
  const activeStatusLabel =
    tasksStatuses.length === 0
      ? null
      : tasksStatuses.map((status) => TASK_STATUS_META[status].label).join(", ");

  const focusTaskOnCanvas = (taskId: string): void => {
    onCloseListPanel();
    atlasRef.current?.flyToTask(taskId, 1.15);
  };

  const openTaskDetailFromList = (taskId: string): void => {
    onCloseListPanel();
    nav.selectTaskFromList(taskId);
  };

  return (
    <div className="workspace-split" data-view="board">
      <div className="workspace-task-surface">
        <div className="view-body" data-view="board" ref={workspaceRef}>
          <div
            className="workspace-view-layer"
            inert={!boardMode || reportView !== null ? true : undefined}
          >
            <TaskGraphView
              tasks={focusFilteredTasks}
              allTasks={
                focusWorkerId === null
                  ? perspectiveTasks
                  : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId)
              }
              filterActive={statuses.size > 0 || perspective === "active"}
              workers={workers}
              selectedTaskId={hub.selectedTaskId}
              inspectorOpen={inspector.open && !inspector.expanded}
              activeStatusLabel={activeStatusLabel}
              scopeKey={`${currentSpace ?? "none"}::${perspective}::${
                activeStatusLabel ?? "all"
              }::${focusWorkerId ?? "any"}`}
              onToggleInspector={onToggleInspector}
              onFit={onFit}
              onArrange={() => atlasRef.current?.arrange()}
              onRestore={() => atlasRef.current?.restore()}
              onSelectTask={(taskId) => {
                if (!boardMode) onCloseListPanel();
                nav.selectTaskFromList(taskId);
              }}
              onClearSelection={nav.clearSelection}
              onClearFilter={model.clearFilter}
              onShowAll={perspective === "active" ? () => model.setPerspective("all") : undefined}
              onBoardMetaChange={setAtlasMeta}
              flyToTaskId={nav.flyToTaskId}
              onFlightHandled={() => nav.setFlyToTaskId(null)}
              onIsolationChange={setCanvasIsolated}
              controlsRef={atlasRef}
              taskContextById={taskContextById}
            />
          </div>
          {!boardMode ? (
            <TaskListPanel
              rows={rows}
              workers={workers}
              selectedTaskId={hub.selectedTaskId}
              allExpanded={allExpanded}
              hasTreeRows={hasTreeRows}
              filterActive={filterActive}
              focusWorkerName={focusWorker ? workerLabel(focusWorker) : null}
              onClearWorkerFilter={focusWorker ? () => setFocusWorkerId(null) : undefined}
              onSelectTask={focusTaskOnCanvas}
              onOpenDetail={openTaskDetailFromList}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onClearFilters={model.clearFilter}
              onClose={onCloseListPanel}
              returnFocusRef={listTriggerRef}
            />
          ) : null}
          {reportView === null ? null : (
            <TaskReportPane
              report={reportView}
              onClose={closeReport}
              onCopyText={copyText}
              liveTask={hub.selectedTask}
            />
          )}
        </div>
        {children}
      </div>
    </div>
  );
}
