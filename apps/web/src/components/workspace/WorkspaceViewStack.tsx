/** The Topology Canvas, By Worker Swimlanes, Standalone History Ledger, List, and report layers. */

import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { SearchSession } from "../../state/useHubSearch";
import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { canvasSelection, useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { TaskStatus } from "../../api/types";
import type { SnapshotTaskSummary } from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { statusSetIncludes } from "../../model/taskFilters";
import { partitionTopologyTasks } from "../../model/topologyPartition";
import { TaskGraphView } from "../TaskGraphView";
import type { CameraBookmark } from "../atlas/useAtlasViewport";
import type { TaskGraphControls } from "../TaskGraphView";
import { ByWorkerCanvas } from "../workers/ByWorkerCanvas";
import { StandaloneHistoryLedger } from "./StandaloneHistoryLedger";
import type { FinderPosition } from "./TaskListPanel";

const TaskListPanel = lazy(() => import("./TaskListPanel").then(module => ({ default: module.TaskListPanel })));

export function WorkspaceViewStack({
  model, historyOpen, onHistoryOpenChange,
  previewTask,
  nav,
  workspaceRef,
  atlasRef,
  listTriggerRef,
  relationTasks,
  searchSession,
}: {
  readonly historyOpen: boolean;
  readonly onHistoryOpenChange: (open: boolean) => void;
  readonly previewTask?: string | null;
  readonly model: ReturnType<typeof useWorkspaceModel>;
  readonly nav: ReturnType<typeof useWorkspaceNavigation>;
  readonly workspaceRef: RefObject<HTMLDivElement | null>;
  readonly atlasRef: RefObject<TaskGraphControls | null>;
  readonly listTriggerRef?: RefObject<HTMLButtonElement | null>;
  /** Every loaded Task, so selection focus can follow global relations. */
  readonly searchSession?: SearchSession;
  readonly relationTasks?: readonly SnapshotTaskSummary[];
}) {
  const selectedTaskId = useWorkspaceStore(canvasSelection);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const surface = useWorkspaceStore((s) => s.surface?.kind);
  const boardMode = surface !== "list";
  const camera = useRef<CameraBookmark | null>(null);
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

  const setHistoryOpen = onHistoryOpenChange;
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

  useEffect(() => {
    if (!historyOpen || !surface || surface === "task" || (historyOnly && surface !== "inbox" && surface !== "chat")) return;
    setHistoryOpen(false);
  }, [surface, historyOpen, historyOnly, setHistoryOpen]);
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  const located = useWorkspaceStore(s => s.locatedTaskId);
  useEffect(() => {
    if (located && projection === "topology") {
      setHistoryOpen(false);
      setFlyToTaskId(located);
    }
  }, [located, projection, setHistoryOpen]);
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
      if ((surface && surface.kind !== "chat") || locatedTaskId !== flyToTaskId) return;
      const id = CSS.escape(flyToTaskId);
      const card = workspaceRef.current?.querySelector<HTMLElement>(
        `.atlas-node[data-task-id="${id}"] .triage-open, .atlas-compact-row[data-task-id="${id}"] .atlas-compact-select`,
      );
      card?.focus({ preventScroll: true });
      if (card?.classList.contains("atlas-compact-select")) card.scrollIntoView?.({ block: "nearest" });
    });
  };

  return (
    <div className="workspace-split" inert={surface === "documents" || undefined} data-view="board" data-projection={projection}>
      <div className="workspace-task-surface">
        <div className="view-body" data-view="board" ref={workspaceRef}>
          <div className="workspace-view-layer" inert={!boardMode ? true : undefined}>
            <div className="topology-column" data-history-only={historyOnly || undefined}>
              <div className="topology-canvas-pane" inert={historyOpen || undefined}>
                {projection === "topology" ? (
                  <TaskGraphView
                    camera={camera}
                    previewTask={previewTask}
                    storageKey="myrlet.atlas.positions.unified"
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
                ) : (
                  <ByWorkerCanvas
                    tasks={scopedTasks}
                    workers={workers}
                    relationTasks={relationTasks}
                    selectedTaskId={previewTask ?? located}
                    onSelectTask={(id, order) => nav.open(id, "By Worker", order)}
                  />
                )}
              </div>
              <StandaloneHistoryLedger
                key={currentSpace}
                readingId={nav.reading?.origin === "History" ? nav.reading.id : undefined}
                archiveOnly={model.archiveOnly}
                workers={workers}
                finished={history.standaloneFinished}
                cancelled={history.standaloneCancelled}
                selectedTaskId={selectedTaskId}
                onSelectTask={(id, order) => nav.open(id, "History", order)}
                open={historyOpen}
                onToggleOpen={open => {
                  if (open && (surface === "inbox" || surface === "chat")) onCloseListPanel();
                  setHistoryOpen(open);
                }}
              />
            </div>
          </div>
          {!boardMode ? (
            <Suspense fallback={<div className="surface-loading" role="status">Loading search…</div>}>
              <TaskListPanel
                searchSession={searchSession}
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
            </Suspense>
          ) : null}
        </div>
      </div>
    </div>
  );
}
