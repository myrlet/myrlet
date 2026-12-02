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
import { CommandPalette } from "./CommandPalette";
import { WorkspacePicker } from "./WorkspacePicker";
import { CenterIsland, LeftIsland, RightIsland } from "./CanvasIslands";
import { CapabilitiesPanel } from "./CapabilitiesPanel";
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
    workspaces,
    workspaceIdByTaskId,
    nameByWorkspaceId,
    currentWorkspace,
    setWorkspace,
    scopedTasks,
  } = useTaskWorkspaces(tasks, hub.workspaces);
  /* Tasks in the current scope, and every Task loaded: the picker's `All Tasks`
     row states the second, the status bar the first. */
  const allTasksCount = tasks.length;

  /* A fresh session opens on the dense operational list. */
  const [mode, setMode] = useState<WorkspaceMode>("list");
  /** One Task the canvas should fly to, consumed after the flight. */
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  /* Board-only: when a status filter is active, keep every card in place and
     mute the non-matching ones (`dim`), or show only matches (`hide`). */
  const boardFilterMode = "dim" as const;
  const [workersOpen, setWorkersOpen] = useState(false);
  const [capabilitiesOpen, setCapabilitiesOpen] = useState(false);
  const [atlasMeta, setAtlasMeta] = useState<AtlasBoardMeta>(INITIAL_ATLAS_META);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [reportView, setReportView] = useState<TaskReportView | null>(null);
  const [pendingReportTaskId, setPendingReportTaskId] = useState<string | null>(null);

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
    setStatuses,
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
  const [taskReturn, setTaskReturn] = useState<{
    readonly taskId: string;
    readonly workspace: string | null;
    readonly perspective: "active" | "all";
    readonly statuses: ReadonlySet<TaskStatus>;
    readonly query: string;
    readonly focusWorkerId: string | null;
    readonly mode: WorkspaceMode;
  } | null>(null);
  const [paletteReturn, setPaletteReturn] = useState<{
    readonly taskId: string | null;
    readonly workspace: string | null;
    readonly perspective: "active" | "all";
    readonly statuses: ReadonlySet<TaskStatus>;
    readonly query: string;
    readonly focusWorkerId: string | null;
    readonly mode: WorkspaceMode;
  } | null>(null);
  const focusFilteredTasks = useMemo(
    () =>
      focusWorkerId === null
        ? sortedTasks
        : sortedTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, sortedTasks],
  );
  const { rows, allExpanded, hasTreeRows, toggleExpand, toggleExpandAll } =
    useWorkspaceOutline(focusFilteredTasks, currentWorkspace, selection);

  /* Switching scope clears the status narrowing: the new set is a fresh view,
     not the old workspace's filter applied to unfamiliar Tasks. */
  const changeWorkspace = useCallback(
    (workspace: string) => {
      clearStatuses();
      setQuery("");
      setWorkspace(workspace);
    },
    [clearStatuses, setWorkspace, setQuery],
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
   * A jump from outside the current scope (⌘K, a Worker slot, a related Task)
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
      setQuery("");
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
      setQuery,
    ],
  );

  const selectTaskFromList = useCallback(
    (taskId: string) => {
      setTaskReturn(null);
      setPaletteReturn(null);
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
          query,
          focusWorkerId,
          mode,
        });
      }
      setQuery("");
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
      query,
      setPerspective,
      setQuery,
      setStatuses,
      statuses,
    ],
  );

  const openPaletteTask = useCallback(
    (taskId: string) => {
      setPaletteReturn({
        taskId: hub.selectedTaskId,
        workspace: currentWorkspace,
        perspective,
        statuses,
        query,
        focusWorkerId,
        mode,
      });
      const workspaceId = workspaceIdByTaskId.get(taskId);
      setStatuses(new Set());
      setPerspective("all");
      setQuery("");
      setFocusWorkerId(null);
      if (workspaceId !== undefined) setWorkspace(workspaceId);
      revealTask(taskId);
      setFlyToTaskId(taskId);
    },
    [
      currentWorkspace,
      workspaceIdByTaskId,
      focusWorkerId,
      hub.selectedTaskId,
      mode,
      perspective,
      query,
      revealTask,
      setWorkspace,
      setPerspective,
      setQuery,
      setStatuses,
      statuses,
    ],
  );

  const returnFromPalette = useCallback(() => {
    if (paletteReturn === null) return;
    const source = paletteReturn;
    setPaletteReturn(null);
    setWorkspace(source.workspace ?? ALL_TASKS);
    setPerspective(source.perspective);
    setStatuses(new Set(source.statuses));
    setQuery(source.query);
    setFocusWorkerId(source.focusWorkerId);
    setMode(source.mode);
    if (source.taskId === null) {
      inspector.close();
      void hub.selectTask(null);
    } else {
      inspector.reveal();
      void hub.selectTask(source.taskId);
    }
  }, [
    hub.selectTask,
    inspector.close,
    inspector.reveal,
    paletteReturn,
    setWorkspace,
    setMode,
    setPerspective,
    setQuery,
    setStatuses,
  ]);

  const returnToSourceTask = useCallback(() => {
    if (taskReturn === null) return;
    const source = taskReturn;
    setTaskReturn(null);
    setWorkspace(source.workspace ?? ALL_TASKS);
    setPerspective(source.perspective);
    setStatuses(new Set(source.statuses));
    setQuery(source.query);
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
    setQuery,
    setStatuses,
    taskReturn,
  ]);

  const focusWorkerTasks = useCallback(
    (workerId: string) => {
      clearStatuses();
      setQuery("");
      setPerspective("all");
      setWorkspace(ALL_TASKS);
      setMode("list");
      setFocusWorkerId(workerId);
      setWorkersOpen(false);
    },
    [clearStatuses, setWorkspace, setMode, setPerspective, setQuery],
  );

  const locateTaskInList = useCallback(
    (taskId: string) => {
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
    [allExpanded, toggleExpandAll],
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

  const togglePalette = useCallback(() => setPaletteOpen((current) => !current), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const closeReport = useCallback(() => {
    const restoreScroll = reportView?.scrollTop ?? 0;
    setReportView(null);
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        document
          .querySelector<HTMLElement>('[data-report-trigger="true"]')
          ?.focus({ preventScroll: true });
        const body = document.querySelector<HTMLElement>('.detail-body[role="tabpanel"]');
        if (body !== null) body.scrollTop = restoreScroll;
      });
    });
  }, [reportView]);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const closeShortcuts = useCallback(() => setShortcutsOpen(false), []);
  const closeWorkers = useCallback(() => setWorkersOpen(false), []);
  const toggleWorkers = useCallback(() => setWorkersOpen((current) => !current), []);
  const toggleInspector = useCallback(() => {
    inspector.toggle();
  }, [inspector.toggle]);
  const resetZoom = useCallback(() => atlasRef.current?.resetZoom(), []);
  const fitBoard = useCallback(() => atlasRef.current?.fit(), []);
  const focusSelected = useCallback(() => atlasRef.current?.focusSelected(), []);

  useWorkspaceShortcuts({
    mode,
    paletteOpen,
    shortcutsOpen,
    workersOpen,
    filterApplied: statuses.size > 0 || query.trim() !== "",
    selectionActive: hub.selectedTaskId !== null || inspector.open,
    hasSelectedTask: hub.selectedTaskId !== null,
    togglePalette,
    closePalette,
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
  const displayedTasks = useMemo(
    () =>
      focusWorkerId === null
        ? visibleTasks
        : visibleTasks.filter((task) => task.claimedWorkerId === focusWorkerId),
    [focusWorkerId, visibleTasks],
  );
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
    setReportView({
      taskId: hub.selectedTask.id,
      title: hub.selectedTask.task.title,
      markdown,
      recordedAtMs: hub.selectedTask.resultRecordedAtMs,
      scrollTop: 0,
    });
    setPendingReportTaskId(null);
  }, [hub.selectedTask, hub.selectedTaskId, pendingReportTaskId]);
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
                query={query}
                onChangeQuery={setQuery}
                statuses={statuses}
                statusCounts={perspectiveCounts}
                onToggleStatus={toggleStatus}
                onClearStatuses={clearStatuses}
                workerToken={focusWorkerToken}
                onClearWorker={() => setFocusWorkerId(null)}
                isolated={canvasIsolated}
                onClearIsolation={() => atlasRef.current?.isolateSelected()}
                onOpenPalette={togglePalette}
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
                  data-active={mode === "list"}
                  aria-pressed={mode === "list"}
                  onClick={() => setMode("list")}
                >
                  <ListTree size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>List</span>
                </button>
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
          </div>
        </div>
      </header>

      <div className="workspace-split" data-view={mode}>
        <div className="workspace-task-surface">
          <div className="view-body" data-view={mode} ref={workspaceRef}>
            {paletteReturn === null || reportView !== null ? null : (
              <div className="palette-scope-return">
                <span>已从 ⌘K 打开全局结果</span>
                <button
                  type="button"
                  className="button button-sm button-ghost"
                  onClick={returnFromPalette}
                >
                  ← 返回原范围
                </button>
              </div>
            )}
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
              inspectorOpen={inspector.open}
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
              inspectorOpen={inspector.open}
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
                tasks={displayedTasks}
                onSelectTask={(taskId) => {
                  setReportView(null);
                  setPendingReportTaskId(taskId);
                  selectTaskFromList(taskId);
                }}
              />
            )}
            </div>

            <InspectorSlot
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
                    query,
                    focusWorkerId,
                    mode,
                  });
                }
                focusWorkerTasks(workerId);
              }}
              onExploreRelations={(taskId) => {
                setWorkersOpen(false);
                setMode("board");
                revealTask(taskId);
                window.requestAnimationFrame(() => {
                  window.requestAnimationFrame(() => {
                    atlasRef.current?.focusRelations(taskId);
                  });
                });
              }}
              onOpenReport={setReportView}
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
            />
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
              )} 匹配 · ${atlasMeta.context} 关联上下文 · ${atlasMeta.archived} 已归档`
            : `${displayedTasks.length} 条匹配 · ${allTasksCount} 已加载`}
        </div>
      </footer>

      <CapabilitiesPanel
        open={capabilitiesOpen}
        onClose={() => setCapabilitiesOpen(false)}
        capabilities={hub.capabilities}
      />

      <CommandPalette
        open={paletteOpen}
        mode={mode}
        /* ⌘K searches every loaded Task, not just the current scope; selecting
           one switches the scope to its workspace. */
        tasks={tasks}
        workspaceNameById={nameByWorkspaceId}
        selectedTask={hub.selectedTask}
        theme={theme}
        onClose={() => setPaletteOpen(false)}
        onSelectTask={openPaletteTask}
        onSelectMode={setMode}
        onOpenWorkers={openWorkers}
        onToggleInspector={toggleInspector}
        onFitBoard={() => atlasRef.current?.fit()}
        onArrangeBoard={() => atlasRef.current?.arrange()}
        onChangeTheme={onChangeTheme}
      />

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  );
}
