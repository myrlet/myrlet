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
import { TaskTreeTable } from "../TaskTreeTable";

export function WorkspaceViewStack({
  hub,
  model,
  nav,
  inspector,
  mode,
  boardMode,
  reportView,
  setReportView,
  setPendingReportTaskId,
  tasksTruncated,
  workspaceRef,
  atlasRef,
  setAtlasMeta,
  setCanvasIsolated,
  copyText,
  closeReport,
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
  readonly setReportView: (view: TaskReportView | null) => void;
  readonly setPendingReportTaskId: (taskId: string | null) => void;
  readonly tasksTruncated: boolean;
  readonly workspaceRef: RefObject<HTMLDivElement | null>;
  readonly atlasRef: RefObject<TaskGraphControls | null>;
  readonly setAtlasMeta: (meta: AtlasBoardMeta) => void;
  readonly setCanvasIsolated: (isolated: boolean) => void;
  readonly copyText: (label: string, text: string) => void;
  readonly closeReport: () => void;
  readonly onToggleInspector: () => void;
  readonly onFit: () => void;
  /** Hover card and Inspector, rendered inside the same task surface. */
  readonly children?: ReactNode;
}) {
  const {
    focusWorker,
    focusWorkerId,
    setFocusWorkerId,
    focusWorkerTaskCount,
    focusFilteredTasks,
    perspectiveTasks,
    workers,
    rows,
    allExpanded,
    hasTreeRows,
    filterActive,
    currentWorkspace,
    perspective,
    statuses,
    sort,
    sortByColumn,
    toggleExpand,
    toggleExpandAll,
    taskContextById,
    selectedAncestorIds,
  } = model;
  const tasksStatuses = Array.from(statuses) as TaskStatus[];
  const activeStatusLabel =
    tasksStatuses.length === 0
      ? null
      : tasksStatuses.map((status) => TASK_STATUS_META[status].label).join(", ");
  const boardFilterMode = "dim" as const;

  return (
    <div className="workspace-split" data-view={mode}>
      <div className="workspace-task-surface">
        <div className="view-body" data-view={mode} ref={workspaceRef}>
          {!boardMode && focusWorker !== null && reportView === null ? (
            <div className="list-scope-header">
              <div>
                <span className="workspace-context-kicker">WORKER TASKS</span>
                <strong>
                  {workerLabel(focusWorker)} 的任务 · {focusWorkerTaskCount}
                </strong>
              </div>
              <div className="list-scope-actions">
                {nav.taskReturn === null ? null : (
                  <button
                    type="button"
                    className="button button-sm button-ghost"
                    onClick={nav.returnToSourceTask}
                  >
                    ← 返回原任务
                  </button>
                )}
                <button
                  type="button"
                  className="button button-sm button-ghost"
                  onClick={() => setFocusWorkerId(null)}
                >
                  移除 Worker 筛选
                </button>
              </div>
            </div>
          ) : null}
          <div className="workspace-view-layer" hidden={!boardMode || reportView !== null}>
            <TaskGraphView
              tasks={focusFilteredTasks}
              allTasks={
                focusWorkerId === null
                  ? perspectiveTasks
                  : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId)
              }
              filterMode={boardFilterMode}
              filterActive={statuses.size > 0 || perspective === "active"}
              workers={workers}
              selectedTaskId={hub.selectedTaskId}
              inspectorOpen={inspector.open && !inspector.expanded}
              activeStatusLabel={activeStatusLabel}
              scopeKey={`${currentWorkspace ?? "none"}::${perspective}::${boardFilterMode}::${
                activeStatusLabel ?? "all"
              }::${focusWorkerId ?? "any"}`}
              onToggleInspector={onToggleInspector}
              onFit={onFit}
              onArrange={() => atlasRef.current?.arrange()}
              onRestore={() => atlasRef.current?.restore()}
              onSelectTask={nav.selectTaskFromList}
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
          <div className="workspace-view-layer" hidden={boardMode || reportView !== null}>
            <TaskTreeTable
              rows={rows}
              workers={workers}
              tasksTruncated={tasksTruncated}
              selectedTaskId={hub.selectedTaskId}
              allExpanded={allExpanded}
              hasTreeRows={hasTreeRows}
              inspectorOpen={inspector.open && !inspector.expanded}
              activeStatusLabel={activeStatusLabel}
              filterActive={filterActive}
              sort={sort}
              onSort={sortByColumn}
              showWorkspace={currentWorkspace === null || currentWorkspace === ""}
              onSelectTask={nav.selectTaskFromList}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onToggleInspector={onToggleInspector}
              onCopyId={(taskId: string) => copyText("task id", taskId)}
              onClearFilters={model.clearFilter}
              taskContextById={taskContextById}
              selectedAncestorIds={selectedAncestorIds}
              matchedTaskCount={focusFilteredTasks.length}
              canShowTerminalTasks={perspective === "active"}
              onShowTerminalTasks={() => model.setPerspective("all")}
            />
          </div>
          {reportView === null ? null : (
            <TaskReportPane
              report={reportView}
              onClose={closeReport}
              onCopyText={copyText}
              tasks={focusFilteredTasks}
              liveTask={hub.selectedTask}
              onSelectTask={(taskId) => {
                setReportView(null);
                setPendingReportTaskId(taskId);
                nav.selectTaskFromList(taskId);
              }}
            />
          )}
        </div>
        {children}
      </div>
    </div>
  );
}
