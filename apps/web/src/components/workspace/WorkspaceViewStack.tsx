/** The Topology Canvas, By Worker Swimlanes, Standalone History Ledger, List, and report layers. */

import { useEffect, useMemo, useState } from "react";
import type { RefObject } from "react";

import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { TaskStatus } from "../../api/types";
import type { SnapshotTaskSummary } from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { partitionTopologyTasks } from "../../model/topologyPartition";
import { workerLabel } from "../../model/workerPresence";
import { TaskGraphView } from "../TaskGraphView";
import type { TaskGraphControls } from "../TaskGraphView";
import { ByWorkerCanvas } from "../workers/ByWorkerCanvas";
import { StandaloneHistoryLedger } from "./StandaloneHistoryLedger";
import { TaskListPanel } from "./TaskListPanel";

export function WorkspaceViewStack({
  model,
  nav,
  workspaceRef,
  atlasRef,
  listTriggerRef,
  relationTasks,
}: {
  readonly model: ReturnType<typeof useWorkspaceModel>;
  readonly nav: ReturnType<typeof useWorkspaceNavigation>;
  readonly workspaceRef: RefObject<HTMLDivElement | null>;
  readonly atlasRef: RefObject<TaskGraphControls | null>;
  readonly listTriggerRef?: RefObject<HTMLButtonElement | null>;
  /** Every loaded Task, so selection focus can follow global relations. */
  readonly relationTasks?: readonly SnapshotTaskSummary[];
}) {
  const selectedTaskId = useWorkspaceStore((s) => s.selectedTaskId);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const boardMode = useWorkspaceStore((s) => s.mode === "board");
  const onSelectProjection = useWorkspaceStore((s) => s.setLayoutMode);
  const locateTask = useWorkspaceStore((s) => s.locateTask);
  const setMode = useWorkspaceStore((s) => s.setMode);
  const onCloseListPanel = () => setMode("board");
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
    tasksStatuses.length === 0 ? null : tasksStatuses.map((status) => TASK_STATUS_META[status].label).join(", ");

  const scopedAllTasks = useMemo(
    () =>
      focusWorkerId === null
        ? perspectiveTasks
        : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, perspectiveTasks],
  );

  /* Partition Topology Islands + Live Tasks (on canvas) vs. Standalone Terminal History (bottom ledger). */
  const allPartition = useMemo(() => partitionTopologyTasks(scopedAllTasks), [scopedAllTasks]);
  const filteredPartition = useMemo(() => partitionTopologyTasks(focusFilteredTasks), [focusFilteredTasks]);

  const [historyOpen, setHistoryOpen] = useState(false);

  const canvasTaskIds = useMemo(
    () => new Set(allPartition.canvasTasks.map((task) => task.id)),
    [allPartition.canvasTasks],
  );
  const standaloneHistoryCount =
    filteredPartition.standaloneFinished.length + filteredPartition.standaloneCancelled.length;

  const [finderTarget, setFinderTarget] = useState<string | null>(null);
  const focusTaskOnCanvas = (taskId: string): void => {
    onCloseListPanel();
    onSelectProjection("topology");
    locateTask(taskId);
    if (!canvasTaskIds.has(taskId)) setHistoryOpen(true);
    setFinderTarget(taskId);
  };

  useEffect(() => {
    if (!finderTarget || !boardMode || !canvasTaskIds.has(finderTarget)) return;
    nav.setFlyToTaskId(finderTarget);
    const frame = requestAnimationFrame(() => {
      const card = workspaceRef.current?.querySelector<HTMLElement>(
        `.atlas-node[data-task-id="${CSS.escape(finderTarget)}"] .triage-open, .atlas-compact-row[data-task-id="${CSS.escape(finderTarget)}"] .atlas-compact-select`,
      );
      card?.focus({ preventScroll: true });
      if (card?.classList.contains("atlas-compact-select")) card.scrollIntoView?.({ block: "nearest" });
      setFinderTarget(null);
    });
    return () => cancelAnimationFrame(frame);
  }, [boardMode, canvasTaskIds, finderTarget, nav.setFlyToTaskId, workspaceRef]);

  return (
    <div className="workspace-split" data-view="board" data-projection={projection}>
      <div className="workspace-task-surface">
        <div className="view-body" data-view="board" ref={workspaceRef}>
          <div className="workspace-view-layer" inert={!boardMode ? true : undefined}>
            {projection === "topology" ? (
              <div className="topology-column">
                <div className="topology-canvas-pane">
                  <TaskGraphView
                    tasks={filteredPartition.canvasTasks}
                    allTasks={allPartition.canvasTasks}
                    relationTasks={relationTasks}
                    filterActive={statuses.size > 0 || perspective === "active"}
                    workers={workers}
                    activeStatusLabel={activeStatusLabel}
                    scopeKey={`${currentSpace ?? "none"}::${perspective}::${
                      activeStatusLabel ?? "all"
                    }::${focusWorkerId ?? "any"}`}
                    onSelectTask={(taskId, order) => {
                      if (!boardMode) onCloseListPanel();
                      nav.open(taskId, "Topology", order);
                    }}
                    onClearSelection={nav.clearSelection}
                    onClearFilter={model.clearFilter}
                    onShowAll={perspective !== "all" ? () => model.setPerspective("all") : undefined}
                    flyToTaskId={nav.flyToTaskId}
                    onFlightHandled={() => nav.setFlyToTaskId(null)}
                    controlsRef={atlasRef}
                    standaloneHistoryCount={standaloneHistoryCount}
                    onOpenHistory={() => setHistoryOpen(true)}
                  />
                </div>
                <StandaloneHistoryLedger
                  workers={workers}
                  finished={filteredPartition.standaloneFinished}
                  cancelled={filteredPartition.standaloneCancelled}
                  selectedTaskId={selectedTaskId}
                  onSelectTask={(id, order) => nav.open(id, "History", order)}
                  open={historyOpen}
                  finderTarget={finderTarget}
                  onFinderFocus={() => setFinderTarget(null)}
                  onToggleOpen={setHistoryOpen}
                />
              </div>
            ) : (
              <ByWorkerCanvas
                tasks={model.scopedTasks}
                workers={workers}
                relationTasks={relationTasks}
                selectedTaskId={selectedTaskId}
                onSelectTask={(id, order) => nav.open(id, "By Worker", order)}
              />
            )}
          </div>
          {!boardMode ? (
            <TaskListPanel
              rows={rows}
              workers={workers}
              selectedTaskId={selectedTaskId}
              allExpanded={allExpanded}
              hasTreeRows={hasTreeRows}
              filterActive={filterActive}
              focusWorkerName={focusWorker ? workerLabel(focusWorker) : null}
              onClearWorkerFilter={focusWorker ? () => setFocusWorkerId(null) : undefined}
              onSelectTask={focusTaskOnCanvas}
              onOpenDetail={(id, order) => {
                onCloseListPanel();
                nav.open(id, "List", order);
              }}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onClearFilters={model.clearFilter}
              onClose={onCloseListPanel}
              returnFocusRef={listTriggerRef}
            />
          ) : null}
        </div>
      </div>
    </div>
  );
}
