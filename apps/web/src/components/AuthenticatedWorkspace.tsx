import { Button } from "../shared/ui/Button";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";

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
import { ShortcutsModal } from "./ShortcutsModal";

import type { TaskGraphControls } from "./TaskGraphView";
import type { HubNotificationAlert } from "../model/hubNotifications";
import type { ToastAction } from "../state/useToasts";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../model/workspaceMode";
import { switchCanvasLayout } from "./workspace/switchCanvasLayout";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";
import { WorkspaceChrome } from "./workspace/WorkspaceChrome";
import { WorkspaceViewStack } from "./workspace/WorkspaceViewStack";

const TaskWorkbench = lazy(() => import("./TaskWorkbench").then(module => ({ default: module.TaskWorkbench })));
const WorkersWorkbench = lazy(() => import("./WorkersWorkbench").then(module => ({ default: module.WorkersWorkbench })));
const InboxWorkbench = lazy(() => import("./InboxWorkbench").then(module => ({ default: module.InboxWorkbench })));
const SpaceChatWorkbench = lazy(() => import("./chat/SpaceChatWorkbench").then(module => ({ default: module.SpaceChatWorkbench })));
const DocumentsModal = lazy(() => import("./documents/DocumentsModal").then(module => ({ default: module.DocumentsModal })));
const WebhooksPanel = lazy(() => import("./WebhooksPanel").then(module => ({ default: module.WebhooksPanel })));
const AdminAccessPanel = lazy(() => import("./AdminAccessPanel").then(module => ({ default: module.AdminAccessPanel })));
const CapabilitiesPanel = lazy(() => import("./CapabilitiesPanel").then(module => ({ default: module.CapabilitiesPanel })));
const SpacesPanel = lazy(() => import("./SpacesPanel").then(module => ({ default: module.SpacesPanel })));
const PromptsModal = lazy(() => import("./prompts/PromptsModal").then(module => ({ default: module.PromptsModal })));
const RolesModal = lazy(() => import("./roles/RolesModal").then(module => ({ default: module.RolesModal })));
const SchedulesModal = lazy(() => import("./schedules/SchedulesModal").then(module => ({ default: module.SchedulesModal })));

const loading = <div role="status" className="surface-loading">Loading…</div>;

interface AuthenticatedWorkspaceProps {
  readonly hub: WorkspaceHub;
  readonly baseUrl: string;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly notify: (message: string, tone?: "neutral" | "error", action?: ToastAction) => void;
}

export function AuthenticatedWorkspace({ hub, baseUrl, theme, onChangeTheme, notify }: AuthenticatedWorkspaceProps) {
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
  const readOnly = !!document.querySelector('meta[name="myrlet-read-only"][content="true"]');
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
  const pendingCount = Array.from(inbox.summaryByTask.values()).reduce((n, t) => n + t.pendingDecisionCount, 0) ||
    inbox.messages.filter(m => m.decision && !m.answer && !m.withdrawnAtMs).length;
  const inboxTriggerRef = useRef<HTMLButtonElement>(null);
  const chatTriggerRef = useRef<HTMLButtonElement>(null);
  const docsTriggerRef = useRef<HTMLButtonElement>(null);
  const [editingDocument, setEditingDocument] = useState(false);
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
  const announcedNotifications = useRef(new Set<string>());
  const notificationAlerts = hub.notificationAlerts ?? [];
  useEffect(() => {
    const known = announcedNotifications.current;
    const currentIds = new Set(notificationAlerts.map((alert) => alert.id));
    for (const id of known) {
      if (!currentIds.has(id)) known.delete(id);
    }
    for (const alert of notificationAlerts) {
      if (known.has(alert.id)) continue;
      known.add(alert.id);
      notify(alert.message, alert.tone, notificationAction(alert));
    }
  }, [notify, notificationAction, notificationAlerts]);

  useEffect(() => {
    if (!inboxEnabled && (inboxOpen || surface === "webhooks")) {
      closeSurface();
      if (fromInbox) void hub.selectTask(null);
    }
  }, [inboxEnabled, inboxOpen, fromInbox, closeSurface, hub.selectTask, surface]);
  const reset = useWorkspaceStore((s) => s.resetWorkspaceUi);
  useEffect(() => reset, [reset]);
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
      switchCanvasLayout(workspaceRef.current, next === current ? undefined : () => setProjection(next));
    },
    [closeSurface, setProjection, currentSpace, historyChosenOpen],
  );
  const activeSpace = tasks.find(t => t.kind === "execution" && t.status === "running")?.spaceId
    ?? tasks.find(t => t.kind === "execution" && !["finished", "cancelled", "draft"].includes(t.status))?.spaceId;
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
        /* Administration belongs to the Admin principal only. An Owner-tier
           credential can hold a read-only session, and a transient policy-read
           failure proves nothing: fail closed until the Admin-only read succeeds. */
        canManage={hub.adminAuthorization === "confirmed"}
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
      >
        {fromWorkers && taskPanel()}
      </WorkersWorkbench>
    </Suspense>
  ) : null;

  const focusWorkerToken = focusWorkerName === null ? null : `${focusWorkerName} · ${model.visibleTasks.length}`;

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
      onOpenInboxForTask={inboxEnabled ? (taskId) => openInbox(taskId) : undefined}
    >
      <DispatchProvider client={hub.clientRef.current} tasks={tasks} feed={feed} connected={connection === "connected"} inspect={inspect} byWorker={projection === "workers"}>
      <ActivityUiCacheProvider>
        <div className="workspace-root" data-hub-offline={hub.connection !== "connected" ? "true" : undefined}>
          {/* Drafts can only be left through the document's guarded close action. */}
          <div className="contents" inert={editingDocument || undefined}>
            <WorkspaceChrome
              historyOpen={historyOpen}
              client={hub.clientRef.current}
              canInspectWebhooks={hub.adminAuthorization === "confirmed" && !!hub.clientRef.current}
              connection={hub.connection}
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
              onSelectSpace={space => { if (source) closeSurface(); changeSpace(space); }}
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

            <DispatchNotices connected={connection === "connected"} />
          </div>
          <div className="workspace-stage">
            <WorkspaceViewStack
              history={history}
              historyOpen={historyOpen}
              onHistoryOpenChange={setHistoryOpen}
              previewTask={surface === "inbox" ? previewTask : null}
              model={model}
              nav={navigation}
              workspaceRef={workspaceRef}
              atlasRef={atlasRef}
              listTriggerRef={listTriggerRef}
              relationTasks={tasks}
              searchSession={hub}
            />
            <Suspense fallback={loading}>
              {!fromWorkers && !fromInbox && taskPanel()}
              {chatOpen && (
                <SpaceChatWorkbench key={drawerSpace} clientRef={hub.clientRef} spaceId={drawerSpace}
                  focusMessageId={source?.id} workers={workers} canPost={canWrite} feed={feed}
                  fallbackRef={chatTriggerRef} onOpenTask={locate} onCopyText={copyText}
                  onOpenInbox={inboxEnabled ? id => openInbox(undefined, id) : undefined} onClose={closeSurface} />
              )}
              {surface === "documents" && (
                <DocumentsModal initialId={source?.id} searchTerm={source?.term} key={drawerSpace} clientRef={hub.clientRef} spaceId={drawerSpace} workers={workers}
                  canManage={canWrite} onEditingChange={setEditingDocument} returnFocusRef={docsTriggerRef} onClose={closeSurface} onCopyText={copyText} />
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
                  onClose={closeSurface}
                >
                  {fromInbox && !fromWorkers ? taskPanel : undefined}
                </InboxWorkbench>
              )}
            </Suspense>
          </div>
          {workersPanel}
          <Suspense fallback={loading}>
            {surface === "prompts" && (
              <PromptsModal
                refreshRevision={hub.refreshRevision}
                clientRef={hub.clientRef}
                spaces={spaces}
                workers={workers}
                returnFocusRef={settingsTriggerRef}
                onClose={closeSurface}
                onCopyText={copyText}
              />
            )}

            {surface === "roles" && (
              <RolesModal
                clientRef={hub.clientRef}
                returnFocusRef={settingsTriggerRef}
                onClose={closeSurface}
                onCopyText={copyText}
              />
            )}

            {surface === "schedules" && (
              <SchedulesModal
                clientRef={hub.clientRef}
                returnFocusRef={settingsTriggerRef}
                onClose={closeSurface}
                onCopyText={copyText}
              />
            )}

            {surface === "capabilities" && (
              <CapabilitiesPanel
                open
                onClose={closeSurface}
                capabilities={hub.capabilities}
                canManage={hub.adminAuthorization === "confirmed"}
                returnFocusRef={settingsTriggerRef}
              />
            )}

            {surface === "spaces" && (
              <SpacesPanel
                revision={hub.spaceRevision}
                open
                onClose={closeSurface}
                client={hub.clientRef.current}
                canManage={hub.adminAuthorization === "confirmed"}
                onMutated={() => void hub.refreshSnapshot()}
                returnFocusRef={settingsTriggerRef}
              />
            )}

            {surface === "webhooks" && hub.adminAuthorization === "confirmed" && hub.clientRef.current && (
              <WebhooksPanel client={hub.clientRef.current} failSession={hub.failSession} canTest={canWrite}
                onClose={closeSurface} returnFocusRef={settingsTriggerRef} />
            )}
            {surface === "adminAccess" && (
              <AdminAccessPanel
                revision={hub.accessRevision}
                open
                onClose={closeSurface}
                client={hub.clientRef.current}
                returnFocusRef={settingsTriggerRef}
              />
            )}
          </Suspense>

          <ShortcutsModal
            open={surface === "shortcuts"}
            onClose={closeSurface}
            returnFocusRef={settingsTriggerRef}
          />
        </div>
      </ActivityUiCacheProvider>
      </DispatchProvider>
    </TaskCardFactsProvider>
  );
}
