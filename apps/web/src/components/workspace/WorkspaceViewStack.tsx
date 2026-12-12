/** The Topology Canvas, Worker Slots Swimlanes, Standalone History Ledger, List, and report layers. */

import { useEffect, useMemo, useState } from "react";
import type { ReactNode, RefObject } from "react";

import type { useInspectorPanel } from "../../state/useInspectorPanel";
import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import type { WorkspaceHub } from "../../state/workspaceHub";
import type { WorkspaceMode, WorkspaceProjection } from "../../model/workspaceMode";
import type { TaskStatus } from "../../api/types";
import type { SnapshotTaskSummary } from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { partitionTopologyTasks } from "../../model/topologyPartition";
import { workerLabel } from "../../model/workerPresence";
import { TaskGraphView } from "../TaskGraphView";
import type { AtlasBoardMeta, TaskGraphControls } from "../TaskGraphView";
import { TaskReportPane } from "../TaskReportPane";
import type { TaskReportView } from "../TaskReportPane";
import { WorkerSlotsView } from "../workers/WorkerSlotsView";
import { StandaloneHistoryLedger } from "./StandaloneHistoryLedger";
import { TaskListPanel } from "./TaskListPanel";

export function WorkspaceViewStack({
  hub,
  model,
  nav,
  inspector,
  boardMode,
  projection = "topology",
  onSelectProjection,
  selectedWorkerId = null,
  onSelectWorker,
  onPairWorker,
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
  relationTasks,
  children,
}: {
  readonly hub: WorkspaceHub;
  readonly model: ReturnType<typeof useWorkspaceModel>;
  readonly nav: ReturnType<typeof useWorkspaceNavigation>;
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly mode: WorkspaceMode;
  readonly boardMode: boolean;
  readonly projection?: WorkspaceProjection;
  readonly onSelectProjection: (view: WorkspaceProjection) => void;
  readonly selectedWorkerId?: string | null;
  readonly onSelectWorker?: (workerId: string) => void;
  readonly onPairWorker?: () => void;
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
  /** Every loaded Task, so selection focus can follow global relations. */
  readonly relationTasks?: readonly SnapshotTaskSummary[];
  /** Right Split Workbench (InspectorSlot), rendered as a non-blocking sibling. */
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
  } = model;
  const tasksStatuses = Array.from(statuses) as TaskStatus[];
  const activeStatusLabel =
    tasksStatuses.length === 0
      ? null
      : tasksStatuses.map((status) => TASK_STATUS_META[status].label).join(", ");

  const scopedAllTasks = useMemo(
    () =>
      focusWorkerId === null
        ? perspectiveTasks
        : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, perspectiveTasks],
  );

  /* Partition Topology Islands + Live Tasks (on canvas) vs. Standalone Terminal History (bottom ledger). */
  const allPartition = useMemo(() => partitionTopologyTasks(scopedAllTasks), [scopedAllTasks]);
  const filteredPartition = useMemo(
    () => partitionTopologyTasks(focusFilteredTasks),
    [focusFilteredTasks],
  );

  const [historyOpen, setHistoryOpen] = useState(false);

  const canvasTaskIds = useMemo(
    () => new Set(allPartition.canvasTasks.map((task) => task.id)),
    [allPartition.canvasTasks],
  );
  const standaloneHistoryCount =
    filteredPartition.standaloneFinished.length +
    filteredPartition.standaloneCancelled.length;

  const [finderTarget, setFinderTarget] = useState<string | null>(null);
  const focusTaskOnCanvas = (taskId: string): void => {
    onCloseListPanel();
    onSelectProjection("topology");
    void hub.selectTask(taskId);
    if (!canvasTaskIds.has(taskId)) setHistoryOpen(true);
    setFinderTarget(taskId);
  };

  useEffect(() => {
    if (!finderTarget || !boardMode || !canvasTaskIds.has(finderTarget)) return;
    nav.setFlyToTaskId(finderTarget);
    const frame = requestAnimationFrame(() => {
      const card = workspaceRef.current?.querySelector<HTMLElement>(
        `.atlas-node[data-task-id="${CSS.escape(finderTarget)}"], .atlas-compact-row[data-task-id="${CSS.escape(finderTarget)}"] .atlas-compact-select`,
      );
      card?.focus({ preventScroll: true });
      if (card?.classList.contains("atlas-compact-select")) card.scrollIntoView?.({ block: "nearest" });
      setFinderTarget(null);
    });
    return () => cancelAnimationFrame(frame);
  }, [boardMode, canvasTaskIds, finderTarget, nav.setFlyToTaskId, workspaceRef]);

  const openTaskDetailFromList = (taskId: string, options?: { focus?: boolean }): void => {
    onCloseListPanel();
    /* A keyboard-opened detail takes focus; the finder's List trigger is the
       return point recorded by the inspector. */
    nav.selectTaskFromList(taskId, !canvasTaskIds.has(taskId));
    if (options?.focus) inspector.focusDetail();
  };

  const splitOpen = inspector.open && !inspector.expanded;

  return (
    <div
      className="workspace-split"
      data-view="board"
      data-projection={projection}
      data-workbench-open={splitOpen ? "true" : undefined}
    >
      <div className="workspace-task-surface">
        <div className="view-body" data-view="board" ref={workspaceRef}>
          <div
            className="workspace-view-layer"
            inert={!boardMode || reportView !== null ? true : undefined}
          >
            {projection === "topology" ? (
              <div className="topology-column">
                <div className="topology-canvas-pane">
                  <TaskGraphView
                    tasks={filteredPartition.canvasTasks}
                    allTasks={allPartition.canvasTasks}
                    relationTasks={relationTasks}
                    filterActive={statuses.size > 0 || perspective === "active"}
                    workers={workers}
                    selectedTaskId={hub.selectedTaskId && canvasTaskIds.has(hub.selectedTaskId) ? hub.selectedTaskId : null}
                    returnView={nav.returnView}
                    onViewRestored={() => nav.setReturnView(null)}
                    inspectorOpen={splitOpen}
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
                    onShowAll={
                      perspective !== "all" ? () => model.setPerspective("all") : undefined
                    }
                    onBoardMetaChange={setAtlasMeta}
                    flyToTaskId={nav.flyToTaskId}
                    onFlightHandled={() => nav.setFlyToTaskId(null)}
                    onIsolationChange={setCanvasIsolated}
                    controlsRef={atlasRef}
                    standaloneHistoryCount={standaloneHistoryCount}
                    onOpenHistory={() => setHistoryOpen(true)}
                  />
                </div>
                <StandaloneHistoryLedger
                  workers={workers}
                  finished={filteredPartition.standaloneFinished}
                  cancelled={filteredPartition.standaloneCancelled}
                  selectedTaskId={hub.selectedTaskId}
                  onSelectTask={(taskId) => nav.selectTaskFromList(taskId, true)}
                  open={historyOpen}
                  finderTarget={finderTarget}
                  onFinderFocus={() => setFinderTarget(null)}
                  onToggleOpen={setHistoryOpen}
                />
              </div>
            ) : (
              <WorkerSlotsView
                tasks={perspectiveTasks}
                workers={workers}
                relationTasks={relationTasks}
                selectedTaskId={hub.selectedTaskId}
                selectedWorkerId={selectedWorkerId}
                onSelectTask={(taskId) => nav.jumpToTask(taskId, false)}
                onSelectWorker={(workerId) => onSelectWorker?.(workerId)}
                onPairWorker={onPairWorker}
              />
            )}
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
      </div>
      {children}
    </div>
  );
}
