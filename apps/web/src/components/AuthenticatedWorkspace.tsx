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
import { ListTree, Network, Server } from "lucide-react";

import { TASK_STATUS_META } from "../format";
import type { TaskStatus } from "../api/types";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import { useTaskFilters } from "../state/useTaskFilters";
import type { Theme } from "../state/useAppearance";
import { useInspectorPanel } from "../state/useInspectorPanel";
import type { useHub } from "../state/useHub";
import { ALL_TASKS } from "../model/taskWorkspaces";
import { buildTaskContextIndex } from "../model/taskContext";
import { useTaskWorkspaces } from "../state/useTaskWorkspaces";
import { useCancelReasons } from "../state/useCancelReasons";
import { useWorkspaceOutline } from "../state/useWorkspaceOutline";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { WorkspacePicker } from "./WorkspacePicker";
import { CenterIsland, LeftIsland, RightIsland } from "./CanvasIslands";
import { CapabilitiesPanel } from "./CapabilitiesPanel";
import { TaskHoverCard } from "./TaskHoverCard";
import { HoverTaskDetail } from "./HoverTaskDetail";
import { InspectorSlot } from "./InspectorSlot";
import { ShortcutsModal } from "./ShortcutsModal";

import { TaskGraphView } from "./TaskGraphView";
import type { AtlasBoardMeta, TaskGraphControls } from "./TaskGraphView";
import { TaskTreeTable } from "./TaskTreeTable";
import type { WorkspaceMode } from "../model/workspaceMode";
import { TaskReportPane } from "./TaskReportPane";
import type { TaskReportView } from "./TaskReportPane";
import { WorkersDrawer } from "./WorkersDrawer";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";

const INITIAL_ATLAS_META: AtlasBoardMeta = {
  zoomPercent: 100,
  canRestore: false,
  onCanvas: 0,
  context: 0,
  archived: 0,
};

type WorkspaceHub = Pick<ReturnType<typeof useHub>,
  | "connection" | "eventCursor" | "snapshot" | "tasks" | "workers"
  | "selectedTaskId" | "selectedTask" | "selectedTree" | "detailLoading" | "detailError"
  | "selectTask" | "retrySelected" | "clearDetailError" | "refresh" | "disconnect"
  | "enrollmentCode" | "issuingCode" | "createEnrollmentCode" | "rotateWorker" | "revokeWorker"
  | "approveWorker" | "updateWorker" | "fetchWorkerDetail" | "capabilities" | "workspaces"
  | "workspacesError"
  | "settings" | "settingsError" | "updateSecurityTrust" | "clientRef" | "activityHint"
> & Partial<Pick<ReturnType<typeof useHub>, "watchPreviewActivity">>;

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
    workspaces,
    workspaceIdByTaskId,
    currentWorkspace,
    setWorkspace,
    scopedTasks,
  } = useTaskWorkspaces(tasks, hub.workspaces);
  /* Tasks in the current scope, and every Task loaded: the picker's `All Tasks`
     row states the second, the status bar the first. */
  const allTasksCount = tasks.length;

  /* A fresh session opens on the full Board with every loaded Task in view. */
  const [mode, setMode] = useState<WorkspaceMode>("board");
  /** One Task the canvas should fly to, consumed after the flight. */
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  /* Board-only: when a status filter is active, keep every card in place and
     mute the non-matching ones (`dim`), or show only matches (`hide`). */
  const boardFilterMode = "dim" as const;
  const [workersOpen, setWorkersOpen] = useState(false);
  const [capabilitiesOpen, setCapabilitiesOpen] = useState(false);
  const [atlasMeta, setAtlasMeta] = useState<AtlasBoardMeta>(INITIAL_ATLAS_META);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [reportView, setReportView] = useState<TaskReportView | null>(null);
  const [pendingReportTaskId, setPendingReportTaskId] = useState<string | null>(null);

  const [previewId, setPreviewId] = useState<string | null>(null);
  useEffect(() => {
    hub.watchPreviewActivity?.(previewId);
    return () => hub.watchPreviewActivity?.(null);
  }, [hub.watchPreviewActivity, previewId]);
  const hoverAuthFailure = useCallback((client: NonNullable<typeof hub.clientRef.current>) => {
    if (client === hub.clientRef.current) hub.disconnect();
  }, [hub.clientRef, hub.disconnect]);
  const workspaceRef = useRef<HTMLDivElement>(null);
  const atlasRef = useRef<TaskGraphControls | null>(null);
  /* The real Workers trigger, so a drawer opened from the Inspector still
     returns focus to a mounted control rather than a vanished row. */
  const workersTriggerRef = useRef<HTMLButtonElement | null>(null);
  const inspector = useInspectorPanel({ backgroundRef: workspaceRef });

  const filters = useTaskFilters(scopedTasks);
  const {
    perspective,
    setPerspective,
    statuses,
    setStatuses,
    toggleStatus,
    clearStatuses,
    sort,
    sortByColumn,
    selection,
    visibleTasks,
    perspectiveTasks,
    perspectiveCounts,
    activeCount,
  } = filters;
  const filterActive = statuses.size > 0 || perspective === "active";

  /* A Worker focus narrows both views, so the List rows are built from the
     focused set while the outline's own filter stays the status set. */
  const [focusWorkerId, setFocusWorkerId] = useState<string | null>(null);
  const [taskReturn, setTaskReturn] = useState<{
    readonly taskId: string;
    readonly workspace: string | null;
    readonly perspective: "active" | "all";
    readonly statuses: ReadonlySet<TaskStatus>;
    readonly focusWorkerId: string | null;
    readonly mode: WorkspaceMode;
  } | null>(null);
  const focusFilteredTasks = useMemo(
    () =>
      focusWorkerId === null
        ? visibleTasks
        : visibleTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, visibleTasks],
  );
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(focusFilteredTasks, currentWorkspace, selection, sort);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old workspace's filter applied to unfamiliar Tasks. */
  const changeWorkspace = useCallback(
    (workspace: string) => {
      clearStatuses();
      setWorkspace(workspace);
    },
    [clearStatuses, setWorkspace],
  );
  const clearFilter = useCallback(() => {
    clearStatuses();
  }, [clearStatuses]);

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
   * workspace scope: an operator browsing `All Tasks` keeps that context.
   */
  const revealTask = useCallback(
    (taskId: string) => {
      inspector.reveal();
      void hub.selectTask(taskId);
    },
    [hub.selectTask, inspector.reveal],
  );

  /**
   * A jump from outside the current scope (a Worker slot or a related Task)
   * has to widen the scope first, or the Task would open hidden. In `All Tasks`
   * that is already true, so nothing changes.
   */
  const jumpToTask = useCallback(
    (taskId: string) => {
      const workspaceId = workspaceIdByTaskId.get(taskId);
      if (workspaceId !== undefined && currentWorkspace !== ALL_TASKS && workspaceId !== currentWorkspace) {
        changeWorkspace(workspaceId);
      }
      /* The target may be hidden by any active narrowing. A jump is an explicit
         request to see it, so clear the filter rather than reopening it and
         letting the hidden-selection rule close it again. */
      clearStatuses();
      setPerspective("all");
      if (focusWorkerId !== null) setFocusWorkerId(null);
      revealTask(taskId);
      /* The canvas consumes this once and animates the camera to the card. */
      setFlyToTaskId(taskId);
    },
    [
      clearStatuses,
      currentWorkspace,
      workspaceIdByTaskId,
      focusWorkerId,
      changeWorkspace,
      revealTask,
      setPerspective,
    ],
  );

  const selectTaskFromList = useCallback(
    (taskId: string) => {
      setTaskReturn(null);
      revealTask(taskId);
    },
    [revealTask],
  );

  const openRelatedTask = useCallback(
    (taskId: string) => {
      if (hub.selectedTaskId !== null && taskId !== hub.selectedTaskId) {
        setTaskReturn({
          taskId: hub.selectedTaskId,
          workspace: currentWorkspace,
          perspective,
          statuses,
          focusWorkerId,
          mode,
        });
      }
      setPerspective("all");
      setStatuses(new Set());
      jumpToTask(taskId);
    },
    [
      currentWorkspace,
      focusWorkerId,
      hub.selectedTaskId,
      jumpToTask,
      mode,
      perspective,
      setPerspective,
      setStatuses,
      statuses,
    ],
  );

  const returnToSourceTask = useCallback(() => {
    if (taskReturn === null) return;
    const source = taskReturn;
    setTaskReturn(null);
    setWorkspace(source.workspace ?? ALL_TASKS);
    setPerspective(source.perspective);
    setStatuses(new Set(source.statuses));
    setFocusWorkerId(source.focusWorkerId);
    setMode(source.mode);
    inspector.reveal();
    void hub.selectTask(source.taskId);
  }, [
    hub.selectTask,
    inspector.reveal,
    setWorkspace,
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
      setWorkspace(ALL_TASKS);
      setMode("list");
      setFocusWorkerId(workerId);
      setWorkersOpen(false);
    },
    [clearStatuses, setWorkspace, setMode, setPerspective, inspector.close],
  );

  const locateTaskInList = useCallback(
    (taskId: string) => {
      inspector.close();
      setMode("list");
      if (!allExpanded) toggleExpandAll();
      window.requestAnimationFrame(() => {
        window.requestAnimationFrame(() => {
          const row = document.querySelector<HTMLElement>(
            `.list-row[data-task-id="${taskId}"]`,
          );
          row?.scrollIntoView({ block: "center" });
          row?.focus();
        });
      });
    },
    [allExpanded, toggleExpandAll, inspector.close],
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

  /** A workspace switch or filter never leaves an Inspector open for a hidden Task. */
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
    resetZoom,
    fitBoard,
    focusSelected,
    moveSelection,
  });

  /* ------------------------------ Render ------------------------------- */

  const boardMode = mode === "board";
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
  const taskLabels = useMemo(
    () => new Map(tasks.map((task) => [task.id, task.title || task.id] as const)),
    [tasks],
  );
  const workerOnline = useMemo(
    () => new Map(workers.map((worker) => [worker.workerId, isWorkerOnline(worker)] as const)),
    [workers],
  );
  const cancelReasonById = useCancelReasons(tasks, hub.clientRef, hub.connection);
  const taskContextById = useMemo(
    () => buildTaskContextIndex(tasks, cancelReasonById),
    [cancelReasonById, tasks],
  );
  const selectedAncestorIds = useMemo(() => {
    const result = new Set<string>();
    if (hub.selectedTaskId === null) return result;
    const byId = new Map(tasks.map((task) => [task.id, task] as const));
    let current = byId.get(hub.selectedTaskId)?.parentTaskId ?? null;
    while (current !== null && !result.has(current)) {
      result.add(current);
      current = byId.get(current)?.parentTaskId ?? null;
    }
    return result;
  }, [hub.selectedTaskId, tasks]);
  useEffect(() => {
    if (
      pendingReportTaskId === null ||
      hub.selectedTaskId !== pendingReportTaskId ||
      hub.selectedTask === null
    ) {
      return;
    }
    const markdown =
      hub.selectedTask.resultMarkdown ?? hub.selectedTask.harnessSummary;
    if (markdown === null || markdown.trim() === "") {
      setPendingReportTaskId(null);
      return;
    }
    openReport({
      taskId: hub.selectedTask.id,
      title: hub.selectedTask.task.title,
      markdown,
      recordedAtMs: hub.selectedTask.resultRecordedAtMs,
      scrollTop: 0,
    });
    setPendingReportTaskId(null);
  }, [hub.selectedTask, hub.selectedTaskId, pendingReportTaskId, openReport]);
  /* The canvas owns isolation; the island mirrors its on/off state. */
  const [canvasIsolated, setCanvasIsolated] = useState(false);

  const workersPanel = workersOpen ? (
    <WorkersDrawer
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

  return (
    <div className="workspace-root" data-report-open={reportView === null ? undefined : "true"}>
      <header className="workspace-chrome" aria-label="Workspace navigation">
        <div className="workspace-nav workspace-nav-primary">
          <LeftIsland
            baseUrl={baseUrl}
            connection={hub.connection}
            eventCursor={hub.eventCursor}
            onRefresh={refresh}
          />
          <nav className="workspace-primary-nav" aria-label="Primary workspace">
            <button
              type="button"
              className="workspace-nav-tab"
              data-active="true"
              aria-current="page"
            >
              <ListTree size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>任务</span>
            </button>
          </nav>
          <button
            ref={workersTriggerRef}
            type="button"
            className="workspace-workers-trigger"
            data-open={workersOpen}
            aria-haspopup="dialog"
            aria-expanded={workersOpen}
            onClick={toggleWorkers}
          >
            <Server size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Workers</span>
          </button>
          <span className="header-spacer" />
          <RightIsland
            theme={theme}
            onChangeTheme={onChangeTheme}
            onDisconnect={hub.disconnect}
            onOpenShortcuts={openShortcuts}
            onOpenCapabilities={() => setCapabilitiesOpen(true)}
            settings={hub.settings}
            settingsBusy={settingsBusy}
            settingsError={settingsError ?? hub.settingsError}
            onChangeSecurityTrust={changeSecurityTrust}
          />
        </div>

        <div className="workspace-nav workspace-nav-secondary">
          <CenterIsland
                perspective={perspective}
                activeCount={activeCount}
                onSelectPerspective={setPerspective}
                statuses={statuses}
                statusCounts={perspectiveCounts}
                onToggleStatus={toggleStatus}
                onClearStatuses={clearStatuses}
                workerToken={focusWorkerToken}
                onClearWorker={() => setFocusWorkerId(null)}
                isolated={canvasIsolated}
                onClearIsolation={() => atlasRef.current?.isolateSelected()}
          />
          <div className="workspace-filter-scope">
                <span className="workspace-context-kicker">筛选范围</span>
                <WorkspacePicker
                  workspaces={workspaces}
                  currentWorkspace={currentWorkspace}
                  totalTaskCount={allTasksCount}
                  onSelectWorkspace={changeWorkspace}
                />
                {hub.workspacesError ? (
                  <span
                    className="workspace-catalog-error"
                    role="status"
                    title={hub.workspacesError}
                  >
                    Workspace catalog unavailable; showing Task Workspaces.
                  </span>
                ) : null}
          </div>
          <div className="mode-switch" role="group" aria-label="Task view">
                <button
                  type="button"
                  className="mode-switch-btn"
                  data-active={mode === "board"}
                  aria-pressed={mode === "board"}
                  onClick={() => setMode("board")}
                >
                  <Network size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>Canvas</span>
                </button>
                <button
                  type="button"
                  className="mode-switch-btn"
                  data-active={mode === "list"}
                  aria-pressed={mode === "list"}
                  onClick={() => setMode("list")}
                >
                  <ListTree size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>List</span>
                </button>
          </div>
        </div>
      </header>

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
                  {taskReturn === null ? null : (
                    <button
                      type="button"
                      className="button button-sm button-ghost"
                      onClick={returnToSourceTask}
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
              onToggleInspector={toggleInspector}
              onFit={fitBoard}
              onArrange={() => atlasRef.current?.arrange()}
              onRestore={() => atlasRef.current?.restore()}
              onSelectTask={selectTaskFromList}
              onClearSelection={clearSelection}
              onClearFilter={clearFilter}
              onShowAll={perspective === "active" ? () => setPerspective("all") : undefined}
              onBoardMetaChange={setAtlasMeta}
              flyToTaskId={flyToTaskId}
              onFlightHandled={() => setFlyToTaskId(null)}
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
              onSelectTask={selectTaskFromList}
              onToggleExpand={toggleExpand}
              onToggleExpandAll={toggleExpandAll}
              onToggleInspector={toggleInspector}
              onCopyId={(taskId: string) => copyText("task id", taskId)}
              onClearFilters={clearFilter}
              taskContextById={taskContextById}
              selectedAncestorIds={selectedAncestorIds}
              matchedTaskCount={focusFilteredTasks.length}
              canShowTerminalTasks={perspective === "active"}
              onShowTerminalTasks={() => setPerspective("all")}
              />
            </div>
            {reportView === null ? null : (
              <TaskReportPane
                report={reportView}
                onClose={closeReport}
                onCopyText={copyText}
                tasks={focusFilteredTasks}
                onSelectTask={(taskId) => {
                  setReportView(null);
                  setPendingReportTaskId(taskId);
                  selectTaskFromList(taskId);
                }}
              />
            )}
            </div>

            <TaskHoverCard key={mode} surfaceRef={workspaceRef} tasks={scopedTasks}
              enabled={!inspector.open && !reportView && !workersOpen && !shortcutsOpen && !capabilitiesOpen}
              onWatchTask={setPreviewId}>
              {(task, dismiss) => <HoverTaskDetail key={task.id} summary={task} clientRef={hub.clientRef}
                onAuthFailure={hoverAuthFailure} hubConnected={hub.connection === "connected"}
                activityHint={hub.activityHint} workers={workers} taskLabels={taskLabels} workerOnline={workerOnline}
                onCopyText={copyText} onClose={dismiss} onSelectTask={jumpToTask}
                onToggleExpanded={() => selectTaskFromList(task.id)}
                onOpenReport={report => { void hub.selectTask(task.id); openReport(report); }}
                onOpenWorker={id => { dismiss(); focusWorkerTasks(id); }}
                onExploreRelations={id => { dismiss(); setMode("board"); void hub.selectTask(id); requestAnimationFrame(() => atlasRef.current?.focusRelations(id)); }}
                onLocateInList={id => { dismiss(); locateTaskInList(id); }} />}
            </TaskHoverCard>
            {reportView === null && <InspectorSlot
              inspector={inspector}
              selectedTaskId={hub.selectedTaskId}
              selectedSummary={selectedSummary}
              selectedTask={hub.selectedTask}
              selectedTree={hub.selectedTree}
              loading={hub.detailLoading}
              error={hub.detailError}
              tasks={scopedTasks}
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
              onOpenWorker={(workerId) => {
                if (hub.selectedTaskId !== null) {
                  setTaskReturn({
                    taskId: hub.selectedTaskId,
                    workspace: currentWorkspace,
                    perspective,
                    statuses,
                    focusWorkerId,
                    mode,
                  });
                }
                focusWorkerTasks(workerId);
              }}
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
        </div>
      </div>
      {workersPanel}

      <footer className="workspace-status-bar" aria-label="Workspace status">
        <div className="workspace-status-left">
          <span
            className="connection-dot"
            data-state={hub.connection === "connected" ? "online" : "offline"}
            aria-hidden="true"
          />
          <span className="workspace-status-label">
            Hub{" "}
            {hub.connection === "connected"
              ? "已连接"
              : hub.connection === "reconnecting"
                ? "重连中"
                : hub.connection === "connecting"
                  ? "连接中"
                  : "已断开"}
          </span>
          <span className="workspace-status-divider" aria-hidden="true" />
          <span className="workspace-status-label">
            Workers {workers.filter((worker) => isWorkerOnline(worker)).length}/{workers.length} 在线
          </span>
        </div>
        <div className="workspace-status-right tabular">
          {boardMode
            ? `${Math.max(
                0,
                atlasMeta.onCanvas - atlasMeta.context,
              )} 匹配${atlasMeta.context ? ` · ${atlasMeta.context} 关联上下文` : ""}${atlasMeta.archived ? ` · ${atlasMeta.archived} 已归档` : ""}`
            : `${focusFilteredTasks.length} 条匹配 · ${allTasksCount} 已加载`}
        </div>
      </footer>

      <CapabilitiesPanel
        open={capabilitiesOpen}
        onClose={() => setCapabilitiesOpen(false)}
        capabilities={hub.capabilities}
      />

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  );
}
