/** The Topology Canvas, By Worker Swimlanes, Standalone History Ledger, List, and report layers. */

import { useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { canvasSelection, useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { TaskStatus } from "../../api/types";
import type { SnapshotTaskSummary } from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { statusSetIncludes } from "../../model/taskFilters";
import { partitionTopologyTasks } from "../../model/topologyPartition";
import { TaskGraphView } from "../TaskGraphView";
import type { TaskGraphControls } from "../TaskGraphView";
import { ByWorkerCanvas } from "../workers/ByWorkerCanvas";
import { FlowView } from "../views/FlowView";
import { AttentionBoardView } from "../views/AttentionBoardView";
import { StandaloneHistoryLedger } from "./StandaloneHistoryLedger";
import { TaskListPanel, type FinderPosition } from "./TaskListPanel";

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
  const selectedTaskId = useWorkspaceStore(canvasSelection);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const boardMode = useWorkspaceStore((s) => s.surface?.kind !== "list");
  const finderPosition = useRef<FinderPosition | null>(null);
  useEffect(() => {
    if (boardMode && nav.reading?.origin !== "List") finderPosition.current = null;
  }, [boardMode, nav.reading?.origin]);
  const locateTask = useWorkspaceStore((s) => s.locateTask);
  const onCloseListPanel = useWorkspaceStore((s) => s.closeSurface);
  const {
    focusWorkerName,
    setFocusWorkerId,
    topology,
    scopedTasks,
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

  const [historyChoice, setHistoryChoice] = useState<{ space: string | null; open: boolean }>();
  const setHistoryOpen = (open: boolean) => setHistoryChoice({ space: currentSpace, open });
  const history = useMemo(
    () => (projection === "workers" ? partitionTopologyTasks(scopedTasks, "workers") : topology),
    [projection, scopedTasks, topology],
  );
  const matchingCards = useMemo(
    () => topology.canvasTasks.filter((task) => !statuses.size || statusSetIncludes(statuses, task)),
    [topology, statuses],
  );
  const canvasTaskIds = useMemo(() => new Set(matchingCards.map((task) => task.id)), [matchingCards]);
  const standaloneHistoryCount = history.standaloneFinished.length + history.standaloneCancelled.length;

  const historyOnly = history.canvasTasks.length === 0 && standaloneHistoryCount > 0;
  const historyOpen = historyChoice?.space === currentSpace ? historyChoice.open : historyOnly;

  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  const focusTaskOnCanvas = (id: string) => {
    locateTask(id);
    setFlyToTaskId(id);
  };
  // Focus only after the atlas has revealed a potentially collapsed group.
  const finishFlight = () => {
    if (!flyToTaskId) return;
    setFlyToTaskId(null);
    requestAnimationFrame(() => {
      const { surface, locatedTaskId } = useWorkspaceStore.getState();
      if (surface || locatedTaskId !== flyToTaskId) return;
      const id = CSS.escape(flyToTaskId);
      const card = workspaceRef.current?.querySelector<HTMLElement>(
        `.atlas-node[data-task-id="${id}"] .triage-open, .atlas-compact-row[data-task-id="${id}"] .atlas-compact-select`,
      );
      card?.focus({ preventScroll: true });
      if (card?.classList.contains("atlas-compact-select")) card.scrollIntoView?.({ block: "nearest" });
    });
  };

  return (
    <div className="workspace-split" data-view="board" data-projection={projection}>
      <div className="workspace-task-surface">
        <div className="view-body" data-view="board" ref={workspaceRef}>
          <div className="workspace-view-layer" inert={!boardMode ? true : undefined}>
            <div className="topology-column" data-history-only={historyOnly || undefined}>
              <div className="topology-canvas-pane">
                {projection === "topology" ? (
                  <TaskGraphView
                    tasks={matchingCards}
                    allTasks={topology.canvasTasks}
                    relationIndex={model.graph}
                    filterActive={filterActive || focusWorkerName !== null}
                    workers={workers}
                    activeStatusLabel={activeStatusLabel}
                    scopeKey={`${currentSpace ?? "none"}::${perspective}::${
                      activeStatusLabel ?? "all"
                    }::${model.focusWorkerId ?? "any"}`}
                    onSelectTask={(taskId, order) => {
                      nav.open(taskId, "Topology", order);
                    }}
                    onClearSelection={nav.clearSelection}
                    onClearFilter={model.clearFilter}
                    onShowAll={perspective !== "all" || focusWorkerName !== null ? () => {
                      setFocusWorkerId(null);
                      model.setPerspective("all");
                      model.clearFilter();
                    } : undefined}
                    flyToTaskId={flyToTaskId}
                    onFlightHandled={finishFlight}
                    controlsRef={atlasRef}
                    standaloneHistoryCount={standaloneHistoryCount}
                    onOpenHistory={historyOpen ? undefined : () => setHistoryOpen(true)}
                  />
                ) : projection === "flow" ? (
                  <FlowView
                    tasks={scopedTasks}
                    workers={workers}
                    selectedTaskId={selectedTaskId}
                    onSelectTask={(id, order) => nav.open(id, "Flow", order)}
                  />
                ) : projection === "board" ? (
                  <AttentionBoardView
                    tasks={scopedTasks}
                    workers={workers}
                    selectedTaskId={selectedTaskId}
                    onSelectTask={(id, order) => nav.open(id, "Board", order)}
                  />
                ) : (
                  <ByWorkerCanvas
                    tasks={scopedTasks}
                    workers={workers}
                    relationTasks={relationTasks}
                    selectedTaskId={selectedTaskId}
                    onSelectTask={(id, order) => nav.open(id, "By Worker", order)}
                  />
                )}
              </div>
              {projection !== "flow" && projection !== "board" && (
                <StandaloneHistoryLedger
                  key={currentSpace}
                  archiveOnly={model.archiveOnly}
                  workers={workers}
                  finished={history.standaloneFinished}
                  cancelled={history.standaloneCancelled}
                  selectedTaskId={selectedTaskId}
                  onSelectTask={(id, order) => nav.open(id, "History", order)}
                  open={historyOpen}
                  onToggleOpen={setHistoryOpen}
                />
              )}
            </div>
          </div>
          {!boardMode ? (
            <TaskListPanel
              positionRef={finderPosition}
              rows={rows}
              getSearchRows={model.getSearchRows}
              canvasTaskIds={canvasTaskIds}
              archiveToggle={{
                count: model.listArchivedCount,
                included: model.includeListArchived,
                onChange: model.setIncludeListArchived,
              }}
              workers={workers}
              selectedTaskId={selectedTaskId}
              allExpanded={allExpanded}
              hasTreeRows={hasTreeRows}
              filterActive={filterActive}
              filterLabel={[perspective === "active" && "Active & Blocked", activeStatusLabel].filter(Boolean).join(" · ")}
              focusWorkerName={focusWorkerName}
              onClearWorkerFilter={focusWorkerName !== null ? () => setFocusWorkerId(null) : undefined}
              onSelectTask={focusTaskOnCanvas}
              onOpenDetail={(id, order) => {
                nav.open(id, "List", order);
              }}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onClearFilters={() => {
                model.setPerspective("all");
                model.clearFilter();
              }}
              onClose={onCloseListPanel}
              returnFocusRef={listTriggerRef}
            />
          ) : null}
        </div>
      </div>
    </div>
  );
}
