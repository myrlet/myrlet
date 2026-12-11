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

import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import { hasResultMarkdown } from "../model/taskResult";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { ActivityUiCacheProvider } from "../state/ActivityUiCacheContext";
import type { Theme } from "../state/useAppearance";
import { useInspectorPanel } from "../state/useInspectorPanel";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { AdminAccessPanel } from "./AdminAccessPanel";
import { CapabilitiesPanel } from "./CapabilitiesPanel";
import { InspectorSlot } from "./InspectorSlot";
import { PromptsModal } from "./prompts/PromptsModal";
import { ShortcutsModal } from "./ShortcutsModal";

import type { AtlasBoardMeta, TaskGraphControls } from "./TaskGraphView";
import type { WorkspaceMode, WorkspaceProjection } from "../model/workspaceMode";
import type { TaskReportView } from "./TaskReportPane";
import { WorkersDrawer } from "./WorkersDrawer";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";
import { WorkspaceChrome } from "./workspace/WorkspaceChrome";
import { WorkspaceViewStack } from "./workspace/WorkspaceViewStack";

const INITIAL_ATLAS_META: AtlasBoardMeta = {
  zoomPercent: 100,
  canRestore: false,
  onCanvas: 0,
  context: 0,
};

interface AuthenticatedWorkspaceProps {
  readonly hub: WorkspaceHub;
  readonly baseUrl: string;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly notify: (message: string, tone?: "neutral" | "error") => void;
}

export function AuthenticatedWorkspace({ hub, baseUrl, theme, onChangeTheme, notify }: AuthenticatedWorkspaceProps) {
  const { tasks, workers } = hub;

  /* A fresh session opens on the Topology canvas with every loaded Task in view. */
  const [mode, setMode] = useState<WorkspaceMode>("board");
  const [projection, setProjection] = useState<WorkspaceProjection>("topology");
  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [workersOpen, setWorkersOpen] = useState(false);
  const [promptsOpen, setPromptsOpen] = useState(false);
  const [capabilitiesOpen, setCapabilitiesOpen] = useState(false);
  const [adminAccessOpen, setAdminAccessOpen] = useState(false);
  const promptsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [, setAtlasMeta] = useState<AtlasBoardMeta>(INITIAL_ATLAS_META);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [reportView, setReportView] = useState<TaskReportView | null>(null);
  const [pendingReportTaskId, setPendingReportTaskId] = useState<string | null>(null);

  const workspaceRef = useRef<HTMLDivElement>(null);
  const selectProjection = useCallback(
    (next: WorkspaceProjection) => {
      if (next === projection) return;
      setMode("board");
      setProjection(next);
    },
    [projection],
  );
  const selectedWorkerRecord = useMemo(
    () => (selectedWorkerId === null ? null : (workers.find((w) => w.workerId === selectedWorkerId) ?? null)),
    [selectedWorkerId, workers],
  );
  /* Only the Workers drawer renders latest Worker metrics. Tell the Hub loop so
     a closed drawer does not pay for a Snapshot read on every metrics hint, and
     opening it reads the current values immediately. */
  const setMetricsVisible = hub.setMetricsVisible;
  useEffect(() => {
    setMetricsVisible?.(workersOpen);
  }, [setMetricsVisible, workersOpen]);
  /** Chrome joins the inert background while the workbench is modal. */
  const chromeRef = useRef<HTMLElement | null>(null);
  const extraBackgroundRefs = useMemo(
    () => [chromeRef],
    [],
  );
  const atlasRef = useRef<TaskGraphControls | null>(null);
  /* The real Workers trigger, so a drawer opened from the Inspector still
     returns focus to a mounted control rather than a vanished row. */
  const workersTriggerRef = useRef<HTMLButtonElement | null>(null);
  const settingsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const listTriggerRef = useRef<HTMLButtonElement | null>(null);
  const inspector = useInspectorPanel({
    backgroundRef: workspaceRef,
    extraBackgroundRefs,
  });

  const model = useWorkspaceModel({
    tasks,
    workers,
    catalog: hub.spaces,
    selectedTaskId: hub.selectedTaskId,
    selectedTask: hub.selectedTask,
    clientRef: hub.clientRef,
    connection: hub.connection,
  });
  const {
    spaces,
    spaceIdByTaskId,
    currentSpace,
    setSpace,
    scopedTasks,
    allTasksCount,
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    perspectiveCounts,
    activeCount,
    focusWorkerId,
    setFocusWorkerId,
    rows,
    allExpanded,
    toggleExpandAll,
    changeSpace,
    clearFilter,
    visibleTaskIds,
    selectedSummary,
    focusWorker,
    focusWorkerTaskCount,
    taskLabels,
    workerOnline,
  } = model;

  /* ------------------------------ Selection ---------------------------- */

  const captureCamera = useCallback(() => atlasRef.current?.getCamera() ?? null, []);
  const navigation = useWorkspaceNavigation({
    captureCamera,
    selectedTaskId: hub.selectedTaskId,
    selectTask: hub.selectTask,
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
  });
  const {
    taskReturn,
    revealTask,
    openRelatedTask,
    returnToSourceTask,
    focusWorkerTasks,
    locateTaskInList,
    selectWorkerTask,
    clearSelection,
    selectWorkerFromInspector,
  } = navigation;

  /** A Space switch or filter never leaves an Inspector open for a hidden Task. */
  useEffect(() => {
    if (hub.selectedTaskId === null || visibleTaskIds.has(hub.selectedTaskId)) {
      return;
    }
    clearSelection();
  }, [clearSelection, hub.selectedTaskId, visibleTaskIds]);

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
        window.requestAnimationFrame(() => {
          document
            .querySelector<HTMLElement>(`.list-row[data-task-id="${row.id}"]`)
            ?.focus();
        });
      }
    },
    [rows, hub.selectedTaskId, revealTask],
  );

  const openReport = useCallback((report: TaskReportView) => {
    inspector.close();
    setReportView(report);
  }, [inspector.close]);
  const closeReport = useCallback(() => {
    const restoreScroll = reportView?.scrollTop ?? 0;
    setReportView(null);
    if (hub.selectedTaskId) inspector.reveal();
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        document
          .querySelector<HTMLElement>('[data-report-trigger="true"]')
          ?.focus({ preventScroll: true });
        const body = document.querySelector<HTMLElement>('.detail-body[role="tabpanel"]');
        if (body !== null) body.scrollTop = restoreScroll;
      });
    });
  }, [reportView, hub.selectedTaskId, inspector.reveal]);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const closeShortcuts = useCallback(() => setShortcutsOpen(false), []);
  const closeWorkers = useCallback(() => setWorkersOpen(false), []);
  const toggleWorkers = useCallback(() => setWorkersOpen((current) => !current), []);
  const toggleInspector = useCallback(() => {
    if (!inspector.open && hub.selectedTaskId) inspector.reveal();
    else inspector.toggle();
  }, [inspector.open, inspector.toggle, inspector.reveal, hub.selectedTaskId]);
  const toggleFinder = useCallback(
    () => setMode((current) => (current === "list" ? "board" : "list")),
    [],
  );
  const resetZoom = useCallback(() => atlasRef.current?.resetZoom(), []);
  const fitBoard = useCallback(() => atlasRef.current?.fit(), []);
  const focusSelected = useCallback(() => atlasRef.current?.focusSelected(), []);

  useWorkspaceShortcuts({
    mode,
    shortcutsOpen,
    workersOpen,
    filterApplied: statuses.size > 0,
    selectionActive: hub.selectedTaskId !== null || inspector.open,
    hasSelectedTask: hub.selectedTaskId !== null,
    openShortcuts,
    closeShortcuts,
    closeWorkers,
    clearFilter,
    clearWorkspace: clearSelection,
    toggleInspector,
    toggleFinder,
    resetZoom,
    fitBoard,
    focusSelected,
    moveSelection,
  });

  /* ------------------------------ Render ------------------------------- */

  const boardMode = mode === "board";
  useEffect(() => {
    if (
      pendingReportTaskId === null ||
      hub.selectedTaskId !== pendingReportTaskId ||
      hub.selectedTask === null
    ) {
      return;
    }
    // The reader shows an actual Result only. A Harness Summary is a different
    // fact and is labelled as such in Execution Details; it is never substituted
    // here with the Result's reader, timestamp, or copy semantics.
    const markdown = hub.selectedTask.deliverable.result?.markdown ?? null;
    if (!hasResultMarkdown(markdown)) {
      setPendingReportTaskId(null);
      return;
    }
    openReport({
      taskId: hub.selectedTask.id,
      title: hub.selectedTask.task.title,
      markdown: markdown ?? "",
      recordedAtMs: hub.selectedTask.deliverable.result?.recordedAtMs ?? null,
      scrollTop: 0,
    });
    setPendingReportTaskId(null);
  }, [hub.selectedTask, hub.selectedTaskId, pendingReportTaskId, openReport]);
  /* The canvas owns isolation; the island mirrors its on/off state. */
  const [canvasIsolated, setCanvasIsolated] = useState(false);

  const workersPanel = workersOpen ? (
    <WorkersDrawer
      /* Administration belongs to the Admin principal only. An Owner-tier
         credential can hold a read-only session, and a transient policy-read
         failure proves nothing: fail closed until the Admin-only read succeeds. */
      canManage={hub.adminAuthorization === "confirmed"}
      returnFocusRef={workersTriggerRef}
      baseUrl={baseUrl}
      workers={workers}
      tasks={tasks}
      issued={hub.enrollmentCode}
      busy={hub.issuingCode}
      onClose={closeWorkers}
      onCreateEnrollmentCode={hub.createEnrollmentCode}
      onApproveWorker={approveWorker}
      onRotateWorker={rotateWorker}
      onRevokeWorker={revokeWorker}
      onUpdateWorker={updateWorker}
      onFetchWorkerDetail={hub.fetchWorkerDetail}
      onFetchWorkerMetricsHistory={hub.fetchWorkerMetricsHistory}
      onSelectTask={selectWorkerTask}
      onFocusWorker={(workerId) => {
        focusWorkerTasks(workerId);
      }}
      focusWorkerId={focusWorkerId}
      onOpenPairing={openWorkers}
      onCopyText={copyText}
    />
  ) : null;

  /* The token states the Worker's readable name (workerLabel falls back to a
     short id), never the raw identifier. */
  const focusWorkerToken =
    focusWorkerId === null || focusWorker === null
      ? null
      : `${workerLabel(focusWorker)} · ${focusWorkerTaskCount}`;

  const onlineWorkers = workers.filter(isWorkerOnline);
  const totalSlotCount = onlineWorkers.reduce((sum, worker) => sum + (worker.inventory?.slots ?? 0), 0);
  const occupiedSlotCount = onlineWorkers.reduce((sum, worker) => sum + worker.activeTasks, 0);

  return (
    <TaskCardFactsProvider workers={workers} tasks={scopedTasks} selected={hub.selectedTask} client={hub.connection === "connected" ? hub.clientRef.current : null}>
    <ActivityUiCacheProvider>
      <div
        className="workspace-root"
        data-report-open={reportView === null ? undefined : "true"}
        data-hub-offline={hub.connection !== "connected" ? "true" : undefined}
      >
        <WorkspaceChrome
          elementRef={chromeRef}
          connection={hub.connection}
          workersOpen={workersOpen}
          onToggleWorkers={() => {
            setPromptsOpen(false);
            toggleWorkers();
          }}
          workersTriggerRef={workersTriggerRef}
          onlineWorkerCount={onlineWorkers.length}
          totalWorkerCount={workers.length}
          occupiedSlotCount={occupiedSlotCount}
          totalSlotCount={totalSlotCount}
          pendingWorkerCount={workers.filter((w) => !w.revoked && w.approval === "pending").length}
          promptsOpen={promptsOpen}
          onTogglePrompts={() => {
            setWorkersOpen(false);
            setPromptsOpen((current) => !current);
          }}
          promptsTriggerRef={promptsTriggerRef}
          theme={theme}
          onChangeTheme={onChangeTheme}
          onDisconnect={() => void hub.logout()}
          disconnectPending={hub.logoutPending}
          onOpenShortcuts={openShortcuts}
          onOpenCapabilities={() => setCapabilitiesOpen(true)}
          onOpenAdminAccess={() => setAdminAccessOpen(true)}
          settings={hub.settings}
          settingsBusy={settingsBusy}
          settingsError={settingsError ?? hub.settingsError}
          onChangeSecurityTrust={changeSecurityTrust}
          settingsTriggerRef={settingsTriggerRef}
          listTriggerRef={listTriggerRef}
          perspective={perspective}
          activeCount={activeCount}
          onSelectPerspective={setPerspective}
          statuses={statuses}
          statusCounts={perspectiveCounts}
          onToggleStatus={toggleStatus}
          onClearStatuses={clearStatuses}
          archivedCount={archivedCount}
          workerToken={focusWorkerToken}
          onClearWorker={() => setFocusWorkerId(null)}
          isolated={canvasIsolated}
          onClearIsolation={() => atlasRef.current?.isolateSelected()}
          spaces={spaces}
          currentSpace={currentSpace}
          totalTaskCount={allTasksCount}
          matchingCount={projection === "workers" ? undefined : model.focusFilteredTasks.length}
          tasksTruncated={hub.snapshot?.tasksTruncated}
          onSelectSpace={changeSpace}
          spacesError={hub.spacesError}
          mode={mode}
          onSelectMode={(next) => {
            if (next === "list") inspector.close();
            setMode(next);
          }}
          projection={projection}
          onSelectProjection={selectProjection}
        />

      {hub.logoutError === null ? null : (
        <div className="alert alert-error workspace-logout-error" role="alert">
          <span className="workspace-logout-error-text">{hub.logoutError}</span>
          <button
            type="button"
            className="button button-sm"
            onClick={() => void hub.logout()}
            disabled={hub.logoutPending}
          >
            Retry sign-out
          </button>
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={hub.clearLogoutError}
          >
            Dismiss
          </button>
        </div>
      )}

      <WorkspaceViewStack
        hub={hub}
        model={model}
        nav={navigation}
        inspector={inspector}
        mode={mode}
        boardMode={boardMode}
        projection={projection}
        onSelectProjection={selectProjection}
        selectedWorkerId={selectedWorkerId}
        onSelectWorker={(workerId) => {
          void hub.selectTask(null);
          setSelectedWorkerId(workerId);
          inspector.reveal();
        }}
        onPairWorker={hub.adminAuthorization === "confirmed" ? openWorkers : undefined}
        reportView={reportView}
        tasksTruncated={hub.snapshot?.tasksTruncated ?? false}
        workspaceRef={workspaceRef}
        atlasRef={atlasRef}
        setAtlasMeta={setAtlasMeta}
        setCanvasIsolated={setCanvasIsolated}
        copyText={copyText}
        closeReport={closeReport}
        onCloseListPanel={() => setMode("board")}
        listTriggerRef={listTriggerRef}
        onToggleInspector={toggleInspector}
        onFit={fitBoard}
        relationTasks={tasks}
      >
        {reportView === null && <InspectorSlot
          fromHistory={hub.selectedTaskId !== null && navigation.historyTaskId === hub.selectedTaskId}
          inspector={inspector}
          selectedTaskId={hub.selectedTaskId}
          selectedSummary={selectedSummary}
          selectedTask={hub.selectedTask}
          selectedTree={hub.selectedTree}
          selectedWorker={selectedWorkerRecord}
          onClearWorkerSelection={() => {
            setSelectedWorkerId(null);
            inspector.close();
          }}
          loading={hub.detailLoading}
          error={hub.detailError}
          tasks={scopedTasks}
          tasksTruncated={hub.snapshot?.tasksTruncated ?? false}
          relationTasks={tasks}
          workers={workers}
          onSelectTask={openRelatedTask}
          onClearSelection={clearSelection}
          onCopyText={copyText}
          onRetrySelected={() => {
            void hub.retrySelected();
          }}
          onDismissError={hub.clearDetailError}
          onOpenWorkers={openWorkers}
          clientRef={hub.clientRef}
          hubConnected={hub.connection === "connected"}
          activityHint={hub.activityHint}
          taskLabels={taskLabels}
          workerOnline={workerOnline}
          onOpenWorker={selectWorkerFromInspector}
          onExploreRelations={(taskId) => {
            setWorkersOpen(false);
            setMode("board");
            inspector.close();
            void hub.selectTask(taskId);
            window.requestAnimationFrame(() => {
              window.requestAnimationFrame(() => {
                atlasRef.current?.focusRelations(taskId);
              });
            });
          }}
          onOpenReport={openReport}
          onLocateInList={locateTaskInList}
          returnTask={
            taskReturn === null
              ? null
              : {
                  id: taskReturn.taskId,
                  title: taskLabels.get(taskReturn.taskId) ?? taskReturn.taskId,
                }
          }
          onReturnTask={returnToSourceTask}
        />}
      </WorkspaceViewStack>
      {workersPanel}
      {promptsOpen ? (
        <PromptsModal
          clientRef={hub.clientRef}
          spaces={spaces}
          workers={workers}
          returnFocusRef={promptsTriggerRef}
          onClose={() => setPromptsOpen(false)}
          onCopyText={copyText}
        />
      ) : null}

      <CapabilitiesPanel
        open={capabilitiesOpen}
        onClose={() => setCapabilitiesOpen(false)}
        capabilities={hub.capabilities}
        canManage={hub.adminAuthorization === "confirmed"}
        returnFocusRef={settingsTriggerRef}
      />

      <AdminAccessPanel
        open={adminAccessOpen}
        onClose={() => setAdminAccessOpen(false)}
        client={hub.clientRef.current}
        returnFocusRef={settingsTriggerRef}
      />

      <ShortcutsModal
        open={shortcutsOpen}
        onClose={() => setShortcutsOpen(false)}
        returnFocusRef={settingsTriggerRef}
      />
      </div>
    </ActivityUiCacheProvider>
    </TaskCardFactsProvider>
  );
}
