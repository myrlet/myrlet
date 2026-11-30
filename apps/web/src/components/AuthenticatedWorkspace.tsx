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
import { countTaskRelations } from "./workAtlasLayout";
import type { Theme } from "../state/useAppearance";
import { useInspectorPanel } from "../state/useInspectorPanel";
import type { useHub } from "../state/useHub";
import { useTaskCategories } from "../state/useTaskCategories";
import { useWorkspaceOutline } from "../state/useWorkspaceOutline";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { CommandPalette } from "./CommandPalette";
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
  const [statusMenuOpen, setStatusMenuOpen] = useState(false);
  const [workersOpen, setWorkersOpen] = useState(false);
  const [capabilitiesOpen, setCapabilitiesOpen] = useState(false);
  const [atlasMeta, setAtlasMeta] = useState<AtlasBoardMeta>(INITIAL_ATLAS_META);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  /* Phone layout: the five status counters collapse into one filter menu. */
  const [compactStatusBar, setCompactStatusBar] = useState(false);
  const [dockWorkers, setDockWorkers] = useState(false);

  const workspaceRef = useRef<HTMLDivElement>(null);
  const atlasRef = useRef<TaskGraphControls | null>(null);
  const statusTriggerRef = useRef<HTMLButtonElement | null>(null);
  /* The real Workers trigger, so a drawer opened from ⌘K still returns focus
     to a mounted control rather than to the vanished palette option. */
  const workersTriggerRef = useRef<HTMLButtonElement | null>(null);
  const inspector = useInspectorPanel({ backgroundRef: workspaceRef });

  const {
    statusFilter,
    setStatusFilter,
    clearFilter,
    rows,
    allExpanded,
    statusCounts,
    visibleTasks,
    toggleExpand,
    toggleExpandAll,
  } = useWorkspaceOutline(scopedTasks, currentCategory);

  /* Switching scope clears the status filter: the new set is a fresh view, not
     the old category's filter applied to unfamiliar Tasks. */
  const changeCategory = useCallback(
    (category: string) => {
      clearFilter();
      setCategory(category);
    },
    [clearFilter, setCategory],
  );

  const scopedTaskIds = useMemo(
    () => new Set(scopedTasks.map((task) => task.id)),
    [scopedTasks],
  );

  /** Snapshot facts for the selected Task, used while its detail read is pending. */
  const selectedSummary = useMemo(
    () => tasks.find((task) => task.id === hub.selectedTaskId) ?? null,
    [hub.selectedTaskId, tasks],
  );

  /* ------------------------------ Selection ---------------------------- */

  /** Selecting a Task always reveals its detail in the Inspector. */
  const selectTaskAndReveal = useCallback(
    (taskId: string) => {
      const category = effectiveCategoryByTaskId.get(taskId);
      if (category !== undefined && category !== currentCategory) {
        changeCategory(category);
      }
      if (dockWorkers) setWorkersOpen(false);
      inspector.reveal();
      void hub.selectTask(taskId);
    },
    [currentCategory, dockWorkers, effectiveCategoryByTaskId, hub.selectTask, inspector.reveal, changeCategory],
  );

  const selectWorkerTask = useCallback(
    (taskId: string) => {
      setWorkersOpen(false);
      selectTaskAndReveal(taskId);
    },
    [selectTaskAndReveal],
  );

  /** Clearing the selection retracts the Inspector, restoring full-bleed canvas. */
  const clearSelection = useCallback(() => {
    inspector.close();
    void hub.selectTask(null);
  }, [inspector.close, hub.selectTask]);

  /** A category switch never leaves an Inspector open for a hidden Task. */
  useEffect(() => {
    if (hub.selectedTaskId === null || scopedTaskIds.has(hub.selectedTaskId)) {
      return;
    }
    inspector.close();
    void hub.selectTask(null);
  }, [hub.selectedTaskId, hub.selectTask, inspector.close, scopedTaskIds]);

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

  /* ---------------------------- Responsiveness ------------------------- */

  useEffect(() => {
    if (typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia("(max-width: 820px)");
    const desktop = window.matchMedia("(min-width: 1025px)");
    const sync = (): void => {
      setCompactStatusBar(media.matches);
      if (!media.matches) setStatusMenuOpen(false);
    };
    sync();
    const syncDock = (): void => setDockWorkers(desktop.matches);
    syncDock();
    media.addEventListener("change", sync);
    desktop.addEventListener("change", syncDock);
    return () => {
      media.removeEventListener("change", sync);
      desktop.removeEventListener("change", syncDock);
    };
  }, []);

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
        selectTaskAndReveal(row.id);
      }
    },
    [rows, hub.selectedTaskId, selectTaskAndReveal],
  );

  /** Close the phone status menu and put focus back on its trigger. */
  const closeStatusMenu = useCallback(() => {
    setStatusMenuOpen(false);
    statusTriggerRef.current?.focus();
  }, []);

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
    statusMenuOpen,
    filterApplied: statusFilter !== null,
    selectionActive: hub.selectedTaskId !== null || inspector.open,
    hasSelectedTask: hub.selectedTaskId !== null,
    togglePalette,
    closePalette,
    openShortcuts,
    closeShortcuts,
    closeWorkers,
    closeStatusMenu,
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
  const boardMode = mode === "board";
  /* One honest relationship count for both views: the same three Hub relations
     the Board draws, restricted to the filtered set. Board ownership of it ended
     the state where leaving the Board froze the List on a stale number. */
  const relationCount = countTaskRelations(visibleTasks);
  const activeStatusLabel =
    statusFilter === null ? null : TASK_STATUS_META[statusFilter].label;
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
          {boardMode ? (
            <TaskGraphView
              tasks={visibleTasks}
              workers={workers}
              categories={categories}
              currentCategory={currentCategory}
              totalTaskCount={allTasksCount}
              selectedTaskId={hub.selectedTaskId}
              selectedDetail={hub.selectedTask}
              inspectorOpen={inspector.open && !(dockWorkers && workersOpen)}
              activeStatusLabel={activeStatusLabel}
              onToggleInspector={toggleInspector}
              onSelectCategory={changeCategory}
              onClearFilter={clearFilter}
              onSelectTask={selectTaskAndReveal}
              onClearSelection={clearSelection}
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
              inspectorOpen={inspector.open && !(dockWorkers && workersOpen)}
              activeStatusLabel={activeStatusLabel}
              onSelectTask={selectTaskAndReveal}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onToggleInspector={toggleInspector}
              onCopyId={(taskId: string) => copyText("task id", taskId)}
              hasActiveFilter={statusFilter !== null}
              onClearFilters={clearFilter}
              compact={compactStatusBar}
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
          onSelectTask={selectTaskAndReveal}
          onClearSelection={clearSelection}
          onCopyText={copyText}
          onRetrySelected={() => {
            void hub.retrySelected();
          }}
          onDismissError={hub.clearDetailError}
          onOpenWorkers={openWorkers}
          clientRef={hub.clientRef}
          activityHint={hub.activityHint}
        />}
      </div>

      <StatusBar
        compact={compactStatusBar}
        statusFilter={statusFilter}
        statusCounts={statusCounts}
        totalTasks={totalTasks}
        visibleTasks={visibleTasks.length}
        relationCount={relationCount}
        zoomPercent={boardMode ? atlasMeta.zoomPercent : null}
        menuOpen={statusMenuOpen}
        triggerRef={statusTriggerRef}
        onMenuOpenChange={setStatusMenuOpen}
        onSelectStatus={setStatusFilter}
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
        onSelectTask={selectTaskAndReveal}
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
