/**
 * The authenticated Work Atlas workspace.
 *
 * Mounted only while a Hub session exists, so every listener, overlay, and
 * piece of view state here is released on disconnect or auth loss. It owns the
 * Board/List presentation switch, the one status filter, tree expansion, the
 * Inspector, and the overlay stack; the Hub session, Snapshot, SSE loop,
 * credentials, and Task selection stay with `useHub` and `useTaskDetail`.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { TASK_STATUS_META } from "../format";
import { isWorkerOnline } from "../model/workerPresence";
import { useTaskFilters } from "../state/useTaskFilters";
import { countTaskRelations } from "./workAtlasLayout";
import type { Theme } from "../state/useAppearance";
import { useInspectorPanel } from "../state/useInspectorPanel";
import type { useHub } from "../state/useHub";
import { ALL_TASKS } from "../model/taskCategories";
import { useTaskCategories } from "../state/useTaskCategories";
import { useWorkspaceOutline } from "../state/useWorkspaceOutline";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { CommandPalette } from "./CommandPalette";
import { BoardFilterMode, FilterBar, FilterToken } from "./FilterBar";
import { CapabilitiesPanel } from "./CapabilitiesPanel";
import { InspectorSlot } from "./InspectorSlot";
import { ShortcutsModal } from "./ShortcutsModal";
import { StatusBar } from "./StatusBar";

import { TaskGraphView } from "./TaskGraphView";
import type { AtlasBoardMeta, TaskGraphControls } from "./TaskGraphView";
import { TaskTreeTable } from "./TaskTreeTable";
import { TopBar } from "./TopBar";
import type { WorkspaceMode } from "./TopBar";
import { WorkersDrawer } from "./WorkersDrawer";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";

const INITIAL_ATLAS_META: AtlasBoardMeta = {
  zoomPercent: 100,
  canRestore: false,
};

type WorkspaceHub = Pick<ReturnType<typeof useHub>,
  | "connection" | "eventCursor" | "snapshot" | "tasks" | "workers"
  | "selectedTaskId" | "selectedTask" | "selectedTree" | "detailLoading" | "detailError"
  | "selectTask" | "retrySelected" | "clearDetailError" | "refresh" | "disconnect"
  | "enrollmentCode" | "issuingCode" | "createEnrollmentCode" | "rotateWorker" | "revokeWorker"
  | "approveWorker" | "updateWorker" | "fetchWorkerDetail" | "capabilities"
  | "settings" | "updateSecurityTrust" | "clientRef" | "activityHint"
>;

interface AuthenticatedWorkspaceProps {
  readonly hub: WorkspaceHub;
  readonly baseUrl: string;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly notify: (message: string, tone?: "neutral" | "error") => void;
}

export function AuthenticatedWorkspace({ hub, baseUrl, theme, onChangeTheme, notify }: AuthenticatedWorkspaceProps) {
  const { tasks, workers } = hub;
  const tasksTruncated = hub.snapshot?.tasksTruncated ?? false;
  const {
    categories,
    effectiveCategoryByTaskId,
    currentCategory,
    setCategory,
    scopedTasks,
  } = useTaskCategories(tasks);
  /* Tasks in the current scope, and every Task loaded: the picker's `All Tasks`
     row states the second, the status bar the first. */
  const totalTasks = scopedTasks.length;
  const allTasksCount = tasks.length;

  /* The Board opens first; List provides a compact task outline. */
  const [mode, setMode] = useState<WorkspaceMode>("board");
  /* Board-only: when a status filter is active, keep every card in place and
     mute the non-matching ones (`dim`), or show only matches (`hide`). */
  const [boardFilterMode, setBoardFilterMode] = useState<"dim" | "hide">("dim");
  const [workersOpen, setWorkersOpen] = useState(false);
  const [capabilitiesOpen, setCapabilitiesOpen] = useState(false);
  const [atlasMeta, setAtlasMeta] = useState<AtlasBoardMeta>(INITIAL_ATLAS_META);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  /* The Workers surface is an overlay at every width: it must never squeeze
     the Board or List it is inspecting. */
  const dockWorkers = false;

  const workspaceRef = useRef<HTMLDivElement>(null);
  const atlasRef = useRef<TaskGraphControls | null>(null);
  /* The real Workers trigger, so a drawer opened from ⌘K still returns focus
     to a mounted control rather than to the vanished palette option. */
  const workersTriggerRef = useRef<HTMLButtonElement | null>(null);
  const inspector = useInspectorPanel({ backgroundRef: workspaceRef });

  const filters = useTaskFilters(scopedTasks);
  const {
    perspective,
    setPerspective,
    statuses,
    toggleStatus,
    clearStatuses,
    query,
    setQuery,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    sortedTasks,
    perspectiveCounts,
    activeCount,
  } = filters;
  const filterActive = statuses.size > 0 || query.trim() !== "" || perspective === "active";

  /* A Worker focus narrows both views, so the List rows are built from the
     focused set while the outline's own filter stays the status/query set. */
  const [focusWorkerId, setFocusWorkerId] = useState<string | null>(null);
  const focusFilteredTasks = useMemo(
    () =>
      focusWorkerId === null
        ? sortedTasks
        : sortedTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, sortedTasks],
  );
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(focusFilteredTasks, currentCategory, selection, perspectiveCounts);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old category's filter applied to unfamiliar Tasks. */
  const changeCategory = useCallback(
    (category: string) => {
      clearStatuses();
      setQuery("");
      setCategory(category);
    },
    [clearStatuses, setCategory, setQuery],
  );
  const clearFilter = useCallback(() => {
    clearStatuses();
    setQuery("");
  }, [clearStatuses, setQuery]);

  /* A Task hidden by the current view can never stay selected. */
  const visibleTaskIds = useMemo(
    () => new Set(visibleTasks.map((task) => task.id)),
    [visibleTasks],
  );


  /** Snapshot facts for the selected Task, used while its detail read is pending. */
  const selectedSummary = useMemo(
    () => tasks.find((task) => task.id === hub.selectedTaskId) ?? null,
    [hub.selectedTaskId, tasks],
  );

  /* ------------------------------ Selection ---------------------------- */

  /**
   * Selecting a Task reveals its detail in the Inspector and never moves the
   * category scope: an operator browsing `All Tasks` keeps that context.
   */
  const revealTask = useCallback(
    (taskId: string) => {
      inspector.reveal();
      void hub.selectTask(taskId);
    },
    [hub.selectTask, inspector.reveal],
  );

  /**
   * A jump from outside the current scope (⌘K, a Worker slot, a related Task)
   * has to widen the scope first, or the Task would open hidden. In `All Tasks`
   * that is already true, so nothing changes.
   */
  const jumpToTask = useCallback(
    (taskId: string) => {
      const category = effectiveCategoryByTaskId.get(taskId);
      if (category !== undefined && currentCategory !== ALL_TASKS && category !== currentCategory) {
        changeCategory(category);
      }
      if (focusWorkerId !== null) setFocusWorkerId(null);
      if (dockWorkers) setWorkersOpen(false);
      revealTask(taskId);
    },
    [currentCategory, dockWorkers, effectiveCategoryByTaskId, focusWorkerId, changeCategory, revealTask],
  );

  const selectWorkerTask = useCallback(
    (taskId: string) => {
      setWorkersOpen(false);
      jumpToTask(taskId);
    },
    [jumpToTask],
  );

  /** Clearing the selection retracts the Inspector, restoring full-bleed canvas. */
  const clearSelection = useCallback(() => {
    inspector.close();
    void hub.selectTask(null);
  }, [inspector.close, hub.selectTask]);

  /** A category switch or filter never leaves an Inspector open for a hidden Task. */
  useEffect(() => {
    if (hub.selectedTaskId === null || visibleTaskIds.has(hub.selectedTaskId)) {
      return;
    }
    inspector.close();
    void hub.selectTask(null);
  }, [hub.selectedTaskId, hub.selectTask, inspector.close, visibleTaskIds]);

  /* ------------------------------ Notices ------------------------------ */

  const copyText = useCallback(
    (label: string, text: string) => {
      const clipboard: Clipboard | undefined =
        typeof navigator === "undefined" ? undefined : navigator.clipboard;
      if (!clipboard || typeof clipboard.writeText !== "function") {
        notify(`Could not copy ${label}`, "error");
        return;
      }
      void clipboard.writeText(text).then(
        () => notify(`Copied ${label}`),
        () => notify(`Could not copy ${label}`, "error"),
      );
    },
    [notify],
  );

  const openWorkers = useCallback(() => {
    setWorkersOpen(true);
  }, []);

  /* ----------------------------- Worker ops --------------------------- */

  const {
    refresh,
    rotateWorker,
    revokeWorker,
    approveWorker,
    updateWorker,
    changeSecurityTrust,
    settingsBusy,
    settingsError,
  } = useWorkerCommandNotices(hub, notify);

  /* ------------------------------ Keyboard ----------------------------- */

  const moveSelection = useCallback(
    (direction: 1 | -1) => {
      if (rows.length === 0) {
        return;
      }
      const currentIndex = rows.findIndex((row) => row.id === hub.selectedTaskId);
      const nextIndex =
        currentIndex === -1
          ? direction === 1
            ? 0
            : rows.length - 1
          : Math.min(rows.length - 1, Math.max(0, currentIndex + direction));
      const row = rows[nextIndex];
      if (row !== undefined && row.id !== hub.selectedTaskId) {
        revealTask(row.id);
      }
    },
    [rows, hub.selectedTaskId, revealTask],
  );

  const togglePalette = useCallback(() => setPaletteOpen((current) => !current), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const closeShortcuts = useCallback(() => setShortcutsOpen(false), []);
  const closeWorkers = useCallback(() => setWorkersOpen(false), []);
  const toggleWorkers = useCallback(() => setWorkersOpen((current) => !current), []);
  const toggleInspector = useCallback(() => {
    if (dockWorkers && workersOpen) {
      closeWorkers();
      inspector.reveal();
    } else {
      inspector.toggle();
    }
  }, [closeWorkers, dockWorkers, inspector.reveal, inspector.toggle, workersOpen]);
  const resetZoom = useCallback(() => atlasRef.current?.resetZoom(), []);
  const fitBoard = useCallback(() => atlasRef.current?.fit(), []);
  const focusSelected = useCallback(() => atlasRef.current?.focusSelected(), []);

  useWorkspaceShortcuts({
    mode,
    paletteOpen,
    shortcutsOpen,
    workersOpen,
    workersDocked: dockWorkers,
    statusMenuOpen: false,
    filterApplied: statuses.size > 0 || query.trim() !== "",
    selectionActive: hub.selectedTaskId !== null || inspector.open,
    hasSelectedTask: hub.selectedTaskId !== null,
    togglePalette,
    closePalette,
    openShortcuts,
    closeShortcuts,
    closeWorkers,
    closeStatusMenu: () => undefined,
    clearFilter,
    clearWorkspace: clearSelection,
    toggleInspector,
    resetZoom,
    fitBoard,
    focusSelected,
    moveSelection,
  });

  /* ------------------------------ Render ------------------------------- */

  const onlineWorkerCount = workers.filter(isWorkerOnline).length;
  const pendingWorkerCount = workers.filter(
    (worker) => !worker.revoked && worker.approval === "pending",
  ).length;
  const boardMode = mode === "board";
  /* One honest relationship count for both views: the same three Hub relations
     the Board draws, restricted to the filtered set. Board ownership of it ended
     the state where leaving the Board froze the List on a stale number. */
  const relationCount = countTaskRelations(visibleTasks);
  const activeStatusLabel =
    statuses.size === 0
      ? null
      : [...statuses].map((status) => TASK_STATUS_META[status].label).join(", ");
  /* A Worker's tasks are one quick filter away from the Workers drawer. */
  const focusWorker = useMemo(
    () =>
      focusWorkerId === null
        ? null
        : workers.find((worker) => worker.workerId === focusWorkerId) ?? null,
    [focusWorkerId, workers],
  );
  const focusWorkerTaskCount = useMemo(
    () =>
      focusWorkerId === null
        ? 0
        : focusFilteredTasks.length,
    [focusFilteredTasks, focusWorkerId],
  );
  const focusWorkerLabel = focusWorker?.name?.trim() || focusWorkerId;
  /* A Worker's display name wherever a Task fact names it; the raw id stays in
     the tooltip so it is always recoverable. */
  const workerLabels = useMemo(() => {
    const labels = new Map<string, string>();
    for (const worker of workers) {
      labels.set(worker.workerId, worker.name?.trim() || worker.workerId);
    }
    return labels;
  }, [workers]);
  const displayedTasks = useMemo(
    () =>
      focusWorkerId === null
        ? visibleTasks
        : visibleTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, visibleTasks],
  );
  const workersPanel = workersOpen ? (
    <WorkersDrawer
      docked={dockWorkers}
      canManage={hub.settings !== null}
      returnFocusRef={workersTriggerRef}
      baseUrl={baseUrl}
      workers={workers}
      tasks={tasks}
      issued={hub.enrollmentCode}
      busy={hub.issuingCode}
      onRefresh={async () => {
        await hub.refresh();
      }}
      onClose={closeWorkers}
      onCreateEnrollmentCode={hub.createEnrollmentCode}
      onApproveWorker={approveWorker}
      onRotateWorker={rotateWorker}
      onRevokeWorker={revokeWorker}
      onUpdateWorker={updateWorker}
      onFetchWorkerDetail={hub.fetchWorkerDetail}
      onSelectTask={selectWorkerTask}
      onFocusWorker={(workerId) => {
        /* A Worker's claims cross categories and statuses, so this jump widens
           to All Tasks + All perspective and drops the status narrowing: the
           focus token then states exactly how many of those Tasks it found. */
        clearStatuses();
        setQuery("");
        setPerspective("all");
        setCategory(ALL_TASKS);
        setFocusWorkerId(workerId);
        setWorkersOpen(false);
      }}
      focusWorkerId={focusWorkerId}
      onOpenPairing={openWorkers}
      onCopyText={copyText}
    />
  ) : null;

  return (
    <>
      <TopBar
        mode={mode}
        onSelectMode={setMode}
        baseUrl={baseUrl}
        connection={hub.connection}
        eventCursor={hub.eventCursor}
        onlineWorkerCount={onlineWorkerCount}
        workerCount={workers.length}
        pendingWorkerCount={pendingWorkerCount}
        workersOpen={workersOpen}
        onToggleWorkers={toggleWorkers}
        workersTriggerRef={workersTriggerRef}
        onRefresh={refresh}
        theme={theme}
        onChangeTheme={onChangeTheme}
        onDisconnect={hub.disconnect}
        onOpenShortcuts={openShortcuts}
        settings={hub.settings}
        settingsBusy={settingsBusy}
        settingsError={settingsError}
        onChangeSecurityTrust={changeSecurityTrust}
        onOpenCapabilities={() => setCapabilitiesOpen(true)}
      />

      <div className="workspace-split">
        <div className="view-body" data-view={mode} ref={workspaceRef}>
          <FilterBar
            perspective={perspective}
            activeCount={activeCount}
            totalCount={totalTasks}
            allTasksCount={allTasksCount}
            onSelectPerspective={setPerspective}
            statuses={statuses}
            statusCounts={perspectiveCounts}
            onToggleStatus={toggleStatus}
            onClearStatuses={clearStatuses}
            query={query}
            onChangeQuery={setQuery}
            categories={categories}
            currentCategory={currentCategory}
            onSelectCategory={changeCategory}
            sort={boardMode ? null : sort}
            onSort={boardMode ? undefined : sortByColumn}
          >
            {boardMode ? (
              <BoardFilterMode
                mode={boardFilterMode}
                onChange={setBoardFilterMode}
                disabled={statuses.size === 0 && query.trim() === ""}
              />
            ) : null}
            {focusWorkerId === null ? null : (
              <FilterToken
                label={`Worker ${focusWorkerLabel} · ${focusWorkerTaskCount}`}
                onClear={() => setFocusWorkerId(null)}
              />
            )}
          </FilterBar>

          {boardMode ? (
            <TaskGraphView
              tasks={displayedTasks}
              allTasks={
                focusWorkerId === null
                  ? perspectiveTasks
                  : perspectiveTasks.filter((task) => task.claimedWorkerId === focusWorkerId)
              }
              filterMode={boardFilterMode}
              filterActive={statuses.size > 0 || query.trim() !== ""}
              workers={workers}
              selectedTaskId={hub.selectedTaskId}
              selectedDetail={hub.selectedTask}
              inspectorOpen={inspector.open && !(dockWorkers && workersOpen)}
              activeStatusLabel={activeStatusLabel}
              scopeKey={`${currentCategory ?? "none"}::${perspective}::${boardFilterMode}::${
                activeStatusLabel ?? "all"
              }::${focusWorkerId ?? "any"}`}
              onToggleInspector={toggleInspector}
              onFit={fitBoard}
              onArrange={() => atlasRef.current?.arrange()}
              onRestore={() => atlasRef.current?.restore()}
              onSelectTask={revealTask}
              onClearSelection={clearSelection}
              onClearFilter={clearFilter}
              onBoardMetaChange={setAtlasMeta}
              controlsRef={atlasRef}
            />
          ) : (
            <TaskTreeTable
              rows={rows}
              workers={workers}
              categories={categories}
              currentCategory={currentCategory}
              totalTaskCount={allTasksCount}
              onSelectCategory={changeCategory}
              tasksTruncated={tasksTruncated}
              selectedTaskId={hub.selectedTaskId}
              allExpanded={allExpanded}
              hasTreeRows={hasTreeRows}
              inspectorOpen={inspector.open && !(dockWorkers && workersOpen)}
              activeStatusLabel={activeStatusLabel}
              filterActive={filterActive}
              sort={sort}
              onSort={sortByColumn}
              showCategory={currentCategory === null || currentCategory === ""}
              onSelectTask={revealTask}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onToggleInspector={toggleInspector}
              onCopyId={(taskId: string) => copyText("task id", taskId)}
              onClearFilters={clearFilter}
            />
          )}
        </div>

        {dockWorkers && workersOpen ? workersPanel : <InspectorSlot
          inspector={inspector}
          selectedTaskId={hub.selectedTaskId}
          selectedSummary={selectedSummary}
          selectedTask={hub.selectedTask}
          selectedTree={hub.selectedTree}
          loading={hub.detailLoading}
          error={hub.detailError}
          tasks={scopedTasks}
          workers={workers}
          onSelectTask={jumpToTask}
          onClearSelection={clearSelection}
          onCopyText={copyText}
          onRetrySelected={() => {
            void hub.retrySelected();
          }}
          onDismissError={hub.clearDetailError}
          onOpenWorkers={openWorkers}
          clientRef={hub.clientRef}
          activityHint={hub.activityHint}
          workerLabels={workerLabels}
          onOpenWorker={(workerId) => {
            setFocusWorkerId(workerId);
            setWorkersOpen(true);
          }}
        />}
      </div>

      <StatusBar
        perspectiveCounts={perspectiveCounts}
        statuses={statuses}
        onToggleStatus={toggleStatus}
        totalTasks={totalTasks}
        visibleTasks={
          focusWorkerId === null ? visibleTasks.length : focusFilteredTasks.length
        }
        focusLabel={
          focusWorkerId === null
            ? null
            : `Worker ${focusWorker?.name?.trim() || focusWorkerId}`
        }
        queryActive={query.trim() !== ""}
        relationCount={relationCount}
        zoomPercent={boardMode ? atlasMeta.zoomPercent : null}
        onZoomIn={() => atlasRef.current?.zoomIn()}
        onZoomOut={() => atlasRef.current?.zoomOut()}
        onZoomReset={() => atlasRef.current?.resetZoom()}
        onOpenPalette={togglePalette}
        onOpenShortcuts={openShortcuts}
        onToggleInspector={toggleInspector}
      />

      {!dockWorkers && workersPanel}

      <CapabilitiesPanel
        open={capabilitiesOpen}
        onClose={() => setCapabilitiesOpen(false)}
        capabilities={hub.capabilities}
      />

      <CommandPalette
        open={paletteOpen}
        mode={mode}
        /* ⌘K searches every loaded Task, not just the current scope; selecting
           one switches the scope to its category. */
        tasks={tasks}
        effectiveCategoryByTaskId={effectiveCategoryByTaskId}
        selectedTask={hub.selectedTask}
        theme={theme}
        onClose={() => setPaletteOpen(false)}
        onSelectTask={jumpToTask}
        onSelectMode={setMode}
        onSelectCategory={changeCategory}
        onOpenWorkers={openWorkers}
        onToggleInspector={toggleInspector}
        onFitBoard={() => atlasRef.current?.fit()}
        onArrangeBoard={() => atlasRef.current?.arrange()}
        onChangeTheme={onChangeTheme}
      />

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </>
  );
}
