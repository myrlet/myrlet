import "../styles/workspace-shell.css";
import { Button } from "../shared/ui/Button";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";

import { DispatchProvider } from "../state/DispatchContext";
import { useSpaceFeed } from "../state/useSpaceFeed";
import { DispatchNotices } from "./workspace/DispatchNotices";
import { ALL_TASKS } from "../model/taskSpaces";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { ActivityUiCacheProvider } from "../state/ActivityUiCacheContext";
import type { Theme } from "../state/useAppearance";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { partitionTopologyTasks } from "../model/topologyPartition";
import { useInbox } from "../state/useInbox";

import type { TaskGraphControls } from "./TaskGraphView";
import type { HubNotificationAlert } from "../model/hubNotifications";
import type { ToastAction } from "../state/useToasts";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../model/workspaceMode";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";
import { WorkspaceAdminModals } from "./workspace/WorkspaceAdminModals";
import { WorkspaceChrome } from "./workspace/WorkspaceChrome";
import { WorkspaceViewStack } from "./workspace/WorkspaceViewStack";

const TaskWorkbench = lazy(() => import("./TaskWorkbench").then(module => ({ default: module.TaskWorkbench })));
const WorkersWorkbench = lazy(() => import("./WorkersWorkbench").then(module => ({ default: module.WorkersWorkbench })));
const InboxWorkbench = lazy(() => import("./InboxWorkbench").then(module => ({ default: module.InboxWorkbench })));
const SpaceChatWorkbench = lazy(() => import("./chat/SpaceChatWorkbench").then(module => ({ default: module.SpaceChatWorkbench })));
const DocumentsModal = lazy(() => import("./documents/DocumentsModal").then(module => ({ default: module.DocumentsModal })));

const SETTINGS_SECTIONS = new Set([
  "spaces",
  "prompts",
  "roles",
  "schedules",
  "capabilities",
  "adminAccess",
  "webhooks",
] as const);
type SettingsSection = "spaces" | "prompts" | "roles" | "schedules" | "capabilities" | "adminAccess" | "webhooks";
const LAST_SPACE_KEY = "myrlet.lastSpace";
const LAST_VIEW_KEY = "myrlet.lastView";

function isSettingsSection(value: string | null): value is SettingsSection {
  return value !== null && (SETTINGS_SECTIONS as ReadonlySet<string>).has(value);
}

const loading = <div role="status" className="surface-loading">Loading…</div>;

interface AuthenticatedWorkspaceProps {
  readonly hub: WorkspaceHub;
  readonly baseUrl: string;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly notify: (message: string, tone?: "neutral" | "error", action?: ToastAction, occurrenceId?: string) => void;
  readonly announcedNotifications?: Set<string>;
}

export function AuthenticatedWorkspace({
  hub,
  baseUrl,
  theme,
  onChangeTheme,
  notify,
  announcedNotifications,
}: AuthenticatedWorkspaceProps) {
  const { tasks, workers } = hub;

  const projection = useWorkspaceStore((s) => s.layoutMode);
  const setProjection = useWorkspaceStore((s) => s.setLayoutMode);
  const surface = useWorkspaceStore((s) => s.surface?.kind);
  const navigation = useWorkspaceNavigation(hub.selectTask);
  const { reading, clearSelection } = navigation;
  const fromWorkers = reading?.origin === "Workers";
  const [inspection, setInspection] = useState<typeof reading>(null);
  const inspectingTask = !!inspection && (reading === inspection || fromWorkers || surface === "workers");
  const fromInbox = reading?.origin === "Inbox" || (inspectingTask && inspection?.origin === "Inbox");
  const readOnly = useMemo(
    () => typeof document !== "undefined" && !!document.querySelector('meta[name="myrlet-read-only"][content="true"]'),
    [],
  );
  const canWrite = !readOnly && hub.adminAuthorization === "confirmed" && hub.connection === "connected";
  // Keep a directly linked message available behind a nested task dialog.
  const inboxTarget = useWorkspaceStore(s => s.surface?.kind === "inbox" ? s.surface : null)
    ?? (fromInbox ? reading?.inbox ?? inspection?.inbox : undefined);
  const inboxMessageId = inboxTarget?.messageId;
  const inboxEnabled = hub.adminAuthorization === "confirmed";
  const inboxOpen = surface === "inbox" || fromInbox;
  const chatOpen = surface === "chat";
  const inbox = useInbox(inboxEnabled ? hub.clientRef.current : null, hub.inboxRevision, inboxOpen, hub.failSession, inboxMessageId);
  const [previewTask, setPreviewTask] = useState<string | null>(null);
  const [inboxTaskContext, setInboxTaskContext] = useState<{ returnFocusRef: RefObject<HTMLButtonElement | null>; question?: string } | null>(null);
  const pendingCount = Array.from(inbox.summaryByTask.values()).reduce((n, t) => n + t.pendingDecisionCount, 0) ||
    inbox.messages.filter(m => m.decision && !m.answer && !m.withdrawnAtMs).length;
  const inboxTriggerRef = useRef<HTMLButtonElement>(null);
  const chatTriggerRef = useRef<HTMLButtonElement>(null);
  const docsTriggerRef = useRef<HTMLButtonElement>(null);
  const [editingDocument, setEditingDocument] = useState(false);
  const [documentsFullscreen, setDocumentsFullscreen] = useState(false);
  useEffect(() => {
    if (!inspectingTask) setInspection(null);
  }, [inspectingTask]);
  function closeWorkers() {
    if (!inspection) return closeSurface();
    setInspection(null);
    if (reading !== inspection) {
      // A slot opened another Task. Restore the original order and relation trail
      // and reread its authorized detail rather than caching its contents.
      useWorkspaceStore.getState().openTaskWorkbench(inspection);
      void hub.selectTask(inspection.id);
    }
  }
  const workersOpen = surface === "workers" || fromWorkers || inspectingTask;
  // Heartbeats have no SSE hint. Any newer Snapshot satisfies this read and
  // defers the next one by one sampling interval. The Hub handles tab resume.
  const metricsVisible = (inspectingTask && !fromWorkers) || surface === "workers" || ((!surface || chatOpen || surface === "documents" || surface === "inbox") && projection === "workers");
  const { connection, lastSyncedAtMs, refreshSnapshot } = hub;
  useEffect(() => {
    if (!metricsVisible || connection !== "connected" || lastSyncedAtMs == null || !workers.some(w => w.online)) return;
    const timer = window.setTimeout(() => {
      if (!document.hidden) void refreshSnapshot();
    }, Math.max(0, 10_000 - (Date.now() - lastSyncedAtMs)));
    return () => window.clearTimeout(timer);
  }, [metricsVisible, connection, lastSyncedAtMs, workers, refreshSnapshot]);
  const inspectSpace = useWorkspaceStore(s => s.surface?.kind === "workers" ? s.surface.spaceId : undefined);
  const openInbox = useWorkspaceStore((s) => s.openInbox);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);

  // Stream notifications are lightweight hints only: show an actionable Toast and
  // navigate to the owning panel, where the authoritative read remains the source of truth.
  const openTask = navigation.open;
  const notificationAction = useCallback(
    (alert: HubNotificationAlert): ToastAction | undefined => {
      const target = alert.target;
      switch (target.kind) {
        case "task":
          return {
            label: "Open Task",
            onAction: () => openTask(target.taskId, "Topology"),
          };
        case "inbox":
          if (!inboxEnabled) return undefined;
          return {
            label: "Open Inbox",
            onAction: () => openInbox(target.taskId, target.messageId),
          };
        case "chat":
          return {
            label: "Open Space Chat",
            onAction: () => useWorkspaceStore.getState().openSource(
              "chat", target.messageId, target.spaceId, "",
            ),
          };
        case "workers":
          return {
            label: "Open Workers",
            onAction: () => useWorkspaceStore.getState().openWorkersWorkbench(target.workerId),
          };
      }
    },
    [inboxEnabled, openInbox, openTask],
  );
  const localAnnouncements = useRef(new Set<string>());
  const notificationAlerts = hub.notificationAlerts ?? [];
  useEffect(() => {
    const known = announcedNotifications ?? localAnnouncements.current;
    const currentIds = new Set(notificationAlerts.map((alert) => alert.id));
    for (const id of known) {
      if (!currentIds.has(id)) known.delete(id);
    }
    for (const alert of notificationAlerts) {
      if (known.has(alert.id)) continue;
      known.add(alert.id);
      notify(alert.message, alert.tone, notificationAction(alert), alert.id);
    }
  }, [announcedNotifications, notify, notificationAction, notificationAlerts]);

  useEffect(() => {
    if (!inboxEnabled && (inboxOpen || surface === "webhooks")) {
      closeSurface();
      if (fromInbox) void hub.selectTask(null);
    }
  }, [inboxEnabled, inboxOpen, fromInbox, closeSurface, hub.selectTask, surface]);
  const reset = useWorkspaceStore((s) => s.resetWorkspaceUi);
  useEffect(() => reset, [reset]);
  const stage = useRef<HTMLElement>(null);
  const workspaceRef = useRef<HTMLDivElement>(null);
  /** Chrome joins the inert background while the workbench is modal. */
  const atlasRef = useRef<TaskGraphControls | null>(null);
  const settingsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const listTriggerRef = useRef<HTMLButtonElement | null>(null);
  const model = useWorkspaceModel({
    tasks,
    workers,
    catalog: hub.spaces,
  });
  const {
    spaces,
    currentSpace,
    setSpace,
    allTasksCount,
    perspective,
    setPerspective,
    statuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    canvasCounts,
    activeCount,
    setFocusWorkerId,
    changeSpace,
    clearFilter,
    focusWorkerName,
  } = model;

  const [historyChoice, setHistoryChoice] = useState<{ space: string | null; open: boolean }>();
  const history = useMemo(
    () => (projection === "workers" ? partitionTopologyTasks(model.scopedTasks, "workers") : model.topology),
    [projection, model.scopedTasks, model.topology],
  );
  const standaloneHistoryCount = history.standaloneFinished.length + history.standaloneCancelled.length;
  const historyOnly = history.canvasTasks.length === 0 && standaloneHistoryCount > 0;
  const historyOpen = standaloneHistoryCount > 0 &&
    (historyChoice?.space === currentSpace ? historyChoice.open : historyOnly);
  const historyChosenOpen = historyChoice?.space === currentSpace && historyChoice.open;
  const returnFromInbox = useCallback(() => {
    if (!historyOpen) return;
    const ledger = workspaceRef.current?.querySelector(".history-ledger-drawer");
    const target = ledger?.querySelector<HTMLElement>(".history-ledger-row[data-returned]") ??
      ledger?.querySelector<HTMLElement>('input[type="search"], .history-ledger-row');
    target?.focus({ preventScroll: true });
  }, [historyOpen]);
  const setHistoryOpen = useCallback(
    (open: boolean) => setHistoryChoice({ space: currentSpace, open }),
    [currentSpace],
  );
  const selectProjection = useCallback(
    (next: WorkspaceProjection) => {
      try {
        window.localStorage.setItem(LAST_VIEW_KEY, next);
      } catch {
        // Storage is best-effort.
      }
      const { layoutMode: current, surface } = useWorkspaceStore.getState();
      if (historyChosenOpen) {
        setHistoryChoice({space:currentSpace, open:false});
        if (current !== next) setProjection(next);
        return;
      }
      if (surface?.kind === "documents") {
        closeSurface();
        if (current !== next) setProjection(next);
        return;
      }
      if (current !== next) setProjection(next);
    },
    [closeSurface, setProjection, currentSpace, historyChosenOpen],
  );
  const activeSpace = tasks.find(t => t.status === "running")?.spaceId
    ?? tasks.find(t => !["finished", "cancelled", "draft"].includes(t.status))?.spaceId;
  const [scope, setScope] = useState<string>();
  const source = useWorkspaceStore(s => s.surface?.kind === "chat" || s.surface?.kind === "documents" ? s.surface.source : undefined);
  const drawerSpace = source?.spaceId ?? (currentSpace || (scope && spaces.some(s => s.id === scope) ? scope : activeSpace || spaces[0]?.id));
  const scopeOpen = chatOpen || surface === "documents";
  // Pin the default while the reader is open. A Task finishing must not switch a document mid-edit.
  useEffect(() => {
    setScope(scopeOpen && !currentSpace ? drawerSpace : undefined);
  }, [scopeOpen, drawerSpace, currentSpace]);
  const feed = useSpaceFeed(hub.clientRef.current, drawerSpace, connection === "connected", hub.inboxRevision, chatOpen);
  const inspect = useCallback((id: string) => navigation.open(id, projection === "workers" ? "By Worker" : "Topology"), [navigation.open, projection]);
  const locate = (id: string) => {
    clearStatuses();
    setPerspective("all");
    setFocusWorkerId(null);
    const state = useWorkspaceStore.getState();
    state.locateTask(id);
    if (window.matchMedia?.("(max-width: 760px)").matches) closeSurface();
  };

  /* ------------------------------ Selection ---------------------------- */

  const focusWorkerTasks = (id: string) => {
    if (inspectingTask) {
      setInspection(null);
      void hub.selectTask(null);
    }
    clearStatuses();
    setPerspective("all");
    setSpace(ALL_TASKS);
    openOverlay("list");
    setFocusWorkerId(id);
  };

  /* ------------------------------ Notices ------------------------------ */

  const copyText = useCallback(
    (label: string, text: string) => {
      const clipboard: Clipboard | undefined = typeof navigator === "undefined" ? undefined : navigator.clipboard;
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

  /* ----------------------------- Worker ops --------------------------- */

  const { rotateWorker, revokeWorker, approveWorker, updateWorker, changeSecurityTrust, settingsBusy, settingsError } =
    useWorkerCommandNotices(hub, notify);

  /* ------------------------------ URL Sync ----------------------------- */

  const urlActionsRef = useRef({ changeSpace, openOverlay, setProjection, openInbox, closeSurface, clearSelection, openTask });
  urlActionsRef.current = { changeSpace, openOverlay, setProjection, openInbox, closeSurface, clearSelection, openTask };
  const [urlHydrated, setUrlHydrated] = useState(false);
  const pendingUrlTaskRef = useRef<string | null>(null);
  useEffect(() => {
    if (typeof window === "undefined") return;
    const applyUrl = (initial: boolean) => {
      try {
        const params = new URLSearchParams(window.location.search);
        const urlView = params.get("view");
        if (urlView === "topology" || urlView === "workers") {
          urlActionsRef.current.setProjection(urlView);
        } else if (initial && window.location.search === "") {
          const savedView = window.localStorage.getItem(LAST_VIEW_KEY);
          if (savedView === "topology" || savedView === "workers") {
            urlActionsRef.current.setProjection(savedView);
          }
        } else if (!initial) {
          urlActionsRef.current.setProjection("topology");
        }
        const urlSpace = params.get("space");
        if (urlSpace) {
          urlActionsRef.current.changeSpace(urlSpace);
        } else if (initial && window.location.search === "") {
          const savedSpace = window.localStorage.getItem(LAST_SPACE_KEY);
          if (savedSpace) {
            urlActionsRef.current.changeSpace(savedSpace);
          }
        } else if (!initial) {
          urlActionsRef.current.changeSpace(ALL_TASKS);
        }
        const urlPanel = params.get("panel");
        const urlMsg = params.get("msg");
        if (urlPanel === "settings") {
          const section = params.get("section");
          urlActionsRef.current.openOverlay(isSettingsSection(section) ? section : "spaces");
        } else if (urlPanel === "chat") {
          if (urlMsg) {
            useWorkspaceStore.getState().openSource("chat", urlMsg, urlSpace ?? "", "");
          } else {
            urlActionsRef.current.openOverlay("chat");
          }
        } else if (urlPanel === "inbox") {
          if (urlMsg) {
            urlActionsRef.current.openInbox(undefined, urlMsg);
          } else {
            urlActionsRef.current.openOverlay("inbox");
          }
        } else if (urlPanel === "documents") {
          urlActionsRef.current.openOverlay("documents");
        } else if (urlPanel === "workers") {
          useWorkspaceStore.getState().openWorkersWorkbench();
        } else if (!initial) {
          urlActionsRef.current.closeSurface();
        }
        const urlTask = params.get("task");
        if (urlTask) {
          pendingUrlTaskRef.current = urlTask;
        } else if (!initial) {
          urlActionsRef.current.clearSelection();
        }
      } catch {
        // Ignore malformed URLs in restricted environments.
      }
    };
    applyUrl(true);
    setUrlHydrated(true);
    const onPopState = () => applyUrl(false);
    window.addEventListener("popstate", onPopState);
    return () => {
      window.removeEventListener("popstate", onPopState);
      setUrlHydrated(false);
    };
  }, []);

  useEffect(() => {
    const taskId = pendingUrlTaskRef.current;
    if (!taskId || tasks.length === 0) return;
    pendingUrlTaskRef.current = null;
    if (tasks.some((t) => t.id === taskId)) {
      navigation.open(taskId, projection === "workers" ? "By Worker" : "Topology");
    }
  }, [tasks, navigation, projection]);

  const activeMsgId = surface === "chat" ? source?.id : surface === "inbox" ? inboxMessageId : undefined;
  useEffect(() => {
    if (typeof window === "undefined" || !urlHydrated) return;
    try {
      const url = new URL(window.location.href);
      if (currentSpace && currentSpace !== ALL_TASKS) url.searchParams.set("space", currentSpace);
      else url.searchParams.delete("space");
      if (projection === "workers") url.searchParams.set("view", "workers");
      else url.searchParams.delete("view");
      // Do not rebind the outgoing reader's tab and round to a different task.
      // A deep link already naming the incoming task keeps its explicit scope.
      if (!reading || url.searchParams.get("task") !== reading.id) {
        url.searchParams.delete("tab");
        url.searchParams.delete("round");
      }
      if (reading) url.searchParams.set("task", reading.id);
      else url.searchParams.delete("task");
      if (surface && isSettingsSection(surface)) {
        url.searchParams.set("panel", "settings");
        url.searchParams.set("section", surface);
      } else if (surface && ["chat", "documents", "inbox", "workers"].includes(surface)) {
        url.searchParams.set("panel", surface);
        url.searchParams.delete("section");
      } else {
        url.searchParams.delete("panel");
        url.searchParams.delete("section");
      }
      if (activeMsgId) url.searchParams.set("msg", activeMsgId);
      else url.searchParams.delete("msg");
      const next = `${url.pathname}${url.search}${url.hash}`;
      const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
      if (next !== current) {
        window.history.replaceState(null, "", next);
      }
    } catch {
      // Ignore history errors in restricted environments.
    }
  }, [urlHydrated, currentSpace, projection, reading?.id, surface, activeMsgId]);

  /* ------------------------------ Keyboard ----------------------------- */

  useWorkspaceShortcuts({ atlasRef, historyOpen, filterApplied: statuses.size > 0, clearFilter, clearWorkspace: clearSelection });

  /* ------------------------------ Render ------------------------------- */

  // Keep the originating reader mounted underneath the inspector so its tab,
  // relation trail, scroll position and focus target survive a round trip.
  const taskPanel = (returnTo = listTriggerRef, decisionQuestion?: string) => reading && (
    <Suspense fallback={loading}>
      <TaskWorkbench
        hub={hub}
        nav={navigation}
        decisionQuestion={decisionQuestion}
        onCopyText={copyText}
        fallbackRef={returnTo}
        onInspectWorkers={() => fromWorkers ? clearSelection() : setInspection(reading)}
      />
    </Suspense>
  );
  const workersPanel = workersOpen ? (
    <Suspense fallback={loading}>
      <WorkersWorkbench
        /* Administration belongs to the Admin principal only, and requires a live writable session. */
        canManage={canWrite}
        returnFocusRef={settingsTriggerRef}
        spaces={spaces}
        fromTask={inspectingTask}
        initialSpace={inspectingTask ? hub.selectedTask?.task.spaceId : inspectSpace ?? currentSpace}
        accessSession={hub}
        baseUrl={baseUrl}
        workers={workers}
        tasks={tasks}
        issued={hub.enrollmentCode}
        busy={hub.issuingCode}
        onClose={inspectingTask ? closeWorkers : closeSurface}
        onCreateEnrollmentCode={hub.createEnrollmentCode}
        onApproveWorker={approveWorker}
        onRotateWorker={rotateWorker}
        onRevokeWorker={revokeWorker}
        onUpdateWorker={updateWorker}
        refreshRevision={hub.refreshRevision}
        workerRevision={hub.workerRevision}
        onFetchWorkerDetail={hub.fetchWorkerDetail}
        onSelectTask={(id, order) => navigation.open(id, "Workers", order)}
        onFocusWorker={focusWorkerTasks}
        onCopyText={copyText}
      />
    </Suspense>
  ) : null;

  const focusWorkerToken = focusWorkerName === null ? null : `${focusWorkerName} · ${model.visibleTasks.length}`;
  const openInboxForTask = useCallback((taskId: string) => openInbox(taskId), [openInbox]);
  const hasModalOpen = Boolean(
    reading ||
    workersOpen ||
    surface === "list" ||
    surface === "prompts" ||
    surface === "roles" ||
    surface === "schedules" ||
    surface === "capabilities" ||
    surface === "spaces" ||
    surface === "webhooks" ||
    surface === "adminAccess" ||
    surface === "shortcuts",
  );
  const hasDrawerOpen = Boolean((inboxEnabled && inboxOpen) || chatOpen);
  const hasOverlayOpen = hasModalOpen || hasDrawerOpen || surface === "documents";

  return (
    <TaskCardFactsProvider
      workers={workers}
      tasks={tasks}
      graph={model.graph}
      connected={connection === "connected"}
      chatSpace={chatOpen ? drawerSpace : undefined}
      readingId={reading?.id}
      tree={hub.selectedTree?.tasks}
      selected={hub.selectedTask}
      client={hub.clientRef.current}
      invalidateCardsRef={hub.invalidateCardsRef}
      inboxSummaryByTask={inbox.summaryByTask}
      onOpenInboxForTask={inboxEnabled ? openInboxForTask : undefined}
    >
      <DispatchProvider client={hub.clientRef.current} tasks={tasks} feed={feed} connected={connection === "connected"} inspect={inspect} byWorker={projection === "workers"}>
      <ActivityUiCacheProvider>
        <div
          className="workspace-root"
          data-hub-offline={hub.connection !== "connected" ? "true" : undefined}
          data-modal-open={hasModalOpen ? "true" : undefined}
          data-overlay-open={hasOverlayOpen ? "true" : undefined}
          data-drawer-open={hasDrawerOpen ? "true" : undefined}
          data-history-open={historyOpen ? "true" : undefined}
        >
          {/* Drafts can only be left through the document's guarded close action. */}
          <div className="contents" inert={editingDocument || undefined}>
            <a className="workspace-skip button" href="#workspace-content" onClick={event => {
              event.preventDefault();
              stage.current?.focus({ preventScroll: true });
            }}>Skip to workspace</a>
            <WorkspaceChrome
              historyOpen={historyOpen}
              client={hub.clientRef.current}
              canInspectWebhooks={hub.adminAuthorization === "confirmed" && !!hub.clientRef.current}
              canManageSecurity={canWrite}
              readOnly={readOnly}
              connection={hub.connection}
              onReconnect={() => void hub.refreshSnapshot()}
              workers={workers}
              theme={theme}
              onChangeTheme={onChangeTheme}
              onDisconnect={() => void hub.logout()}
              disconnectPending={hub.logoutPending}
              settings={hub.settings}
              settingsBusy={settingsBusy}
              settingsError={settingsError ?? hub.settingsError}
              onChangeSecurityTrust={changeSecurityTrust}
              settingsTriggerRef={settingsTriggerRef}
              listTriggerRef={listTriggerRef}
              inboxTriggerRef={inboxEnabled ? inboxTriggerRef : undefined}
              chatTriggerRef={chatTriggerRef}
              docsTriggerRef={docsTriggerRef}
              hasUnread={inbox.hasUnread}
              pendingCount={pendingCount}
              perspective={perspective}
              activeCount={activeCount}
              onSelectPerspective={setPerspective}
              statuses={statuses}
              statusCounts={canvasCounts}
              onToggleStatus={toggleStatus}
              onClearStatuses={clearStatuses}
              archivedCount={archivedCount}
              workerToken={focusWorkerToken}
              onClearWorker={() => setFocusWorkerId(null)}
              onClearIsolation={() => atlasRef.current?.isolateSelected()}
              spaces={spaces}
              currentSpace={currentSpace}
              scopedTasks={model.scopedTasks}
              totalTaskCount={allTasksCount}
              matchingCount={projection === "workers" ? undefined : model.visibleTasks.length}
              tasksTruncated={hub.snapshot?.tasksTruncated}
              onSelectSpace={space => {
                try {
                  if (space && space !== ALL_TASKS) window.localStorage.setItem(LAST_SPACE_KEY, space);
                  else window.localStorage.removeItem(LAST_SPACE_KEY);
                } catch {
                  // Storage is best-effort.
                }
                if (source) closeSurface();
                changeSpace(space);
              }}
              spacesError={hub.spacesError}
              onSelectProjection={selectProjection}
            />

            {hub.logoutError === null ? null : (
              <div className="alert alert-error workspace-logout-error" role="alert">
                <span className="workspace-logout-error-text">{hub.logoutError}</span>
                <Button
                  size="sm"
                  onClick={() => void hub.logout()}
                  disabled={hub.logoutPending}
                >
                  Retry sign-out
                </Button>
                <Button size="sm" variant="ghost" onClick={hub.clearLogoutError}>
                  Dismiss
                </Button>
              </div>
            )}

            <DispatchNotices
              connected={connection === "connected"}
              showAttention={projection === "topology" && surface !== "documents" && !historyOpen}
            />
          </div>
          <main id="workspace-content" ref={stage} tabIndex={-1} className="workspace-stage" aria-label="Workspace">
            {/* Keep the drawer's inert target stable when switching Spaces. */}
            <div className="workspace-split" data-view="board" data-projection={projection}
              inert={(surface === "documents" && documentsFullscreen) || undefined}>
              <div className="workspace-task-surface">
                {/* Local camera, minimap search, staging and cursor belong to one Space. */}
                <WorkspaceViewStack
                  key={currentSpace}
                  history={history}
                  historyOpen={historyOpen}
                  onHistoryOpenChange={setHistoryOpen}
                  previewTask={surface === "inbox" ? previewTask : null}
                  model={model}
                  reading={reading}
                  openTask={openTask}
                  clearSelection={clearSelection}
                  workspaceRef={workspaceRef}
                  atlasRef={atlasRef}
                  listTriggerRef={listTriggerRef}
                  relationTasks={tasks}
                />
              </div>
            </div>
            <Suspense fallback={loading}>
              {chatOpen && (
                <SpaceChatWorkbench key={drawerSpace} clientRef={hub.clientRef} spaceId={drawerSpace}
                  focusMessageId={source?.id} workers={workers} canPost={canWrite} feed={feed}
                  fallbackRef={chatTriggerRef} onOpenTask={locate} onCopyText={copyText}
                  onOpenInbox={inboxEnabled ? id => openInbox(undefined, id) : undefined} onClose={closeSurface} />
              )}
              {surface === "documents" && (
                <DocumentsModal initialId={source?.id} searchTerm={source?.term} key={drawerSpace} clientRef={hub.clientRef} spaceId={drawerSpace} workers={workers}
                  canManage={canWrite} onEditingChange={setEditingDocument} onFullscreenChange={setDocumentsFullscreen} returnFocusRef={docsTriggerRef} onClose={closeSurface} onCopyText={copyText} />
              )}
              {inboxEnabled && inboxOpen && (
                <InboxWorkbench
                  inbox={inbox}
                  onPreview={setPreviewTask}
                  pendingFirst={!!pendingCount && !inboxTarget?.taskId && !inboxMessageId}
                  workers={workers}
                  tasks={tasks}
                  connected={hub.connection === "connected"}
                  focusTaskId={inboxTarget?.taskId}
                  focusMessageId={inboxMessageId}
                  readOnly={readOnly}
                  fallbackRef={inboxTriggerRef}
                  onReturnToHistory={historyOpen ? returnFromInbox : undefined}
                  onOpenTask={id => navigation.open(id, "Inbox")}
                  onOpenChat={(messageId, spaceId) => useWorkspaceStore.getState().openSource("chat", messageId, spaceId ?? drawerSpace, "")}
                  onClose={closeSurface}
                  taskOpen={fromInbox && !fromWorkers && !!reading}
                  onTaskContextChange={setInboxTaskContext}
                />
              )}
            </Suspense>
          </main>
          {!fromWorkers && taskPanel(
            fromInbox ? (inboxTaskContext?.returnFocusRef ?? listTriggerRef) : listTriggerRef,
            fromInbox ? inboxTaskContext?.question : undefined,
          )}
          {workersPanel}
          {fromWorkers && taskPanel(listTriggerRef)}
          <WorkspaceAdminModals
            surface={surface}
            hub={hub}
            spaces={spaces}
            canWrite={canWrite}
            settingsTriggerRef={settingsTriggerRef}
            onClose={closeSurface}
            onCopyText={copyText}
          />
        </div>
      </ActivityUiCacheProvider>
      </DispatchProvider>
    </TaskCardFactsProvider>
  );
}
