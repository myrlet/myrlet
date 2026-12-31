import "../styles/workspace-shell.css";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";

import { DispatchProvider } from "../state/DispatchContext";
import { useSpaceFeed } from "../state/useSpaceFeed";
import { AtlasEmptyScope } from "./atlas/AtlasChrome";
import { WorkspaceNotices } from "./workspace/WorkspaceNotices";
import { DispatchNotices } from "./workspace/DispatchNotices";
import { ALL_TASKS } from "../model/taskSpaces";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { ActivityUiCacheProvider } from "../state/ActivityUiCacheContext";
import type { Theme } from "../state/useAppearance";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";

import type { TaskGraphControls } from "./TaskGraphView";
import type { ToastAction } from "../state/useToasts";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";
import { WorkspaceAdminModals } from "./workspace/WorkspaceAdminModals";
import { WorkspaceChrome } from "./workspace/WorkspaceChrome";
import { WorkspaceViewStack } from "./workspace/WorkspaceViewStack";
import { useWorkspaceHistory } from "./workspace/useWorkspaceHistory";
import { useWorkspaceNotices } from "./workspace/useWorkspaceNotices";
import { useWorkspaceReaders } from "./workspace/useWorkspaceReaders";
import { isSettingsSection, LAST_SPACE_KEY, useWorkspaceUrl } from "./workspace/useWorkspaceUrl";

const TaskWorkbench = lazy(() => import("./TaskWorkbench").then(module => ({ default: module.TaskWorkbench })));
const WorkersWorkbench = lazy(() => import("./WorkersWorkbench").then(module => ({ default: module.WorkersWorkbench })));
const InboxWorkbench = lazy(() => import("./InboxWorkbench").then(module => ({ default: module.InboxWorkbench })));
const SpaceChatWorkbench = lazy(() => import("./chat/SpaceChatWorkbench").then(module => ({ default: module.SpaceChatWorkbench })));
const DocumentsModal = lazy(() => import("./documents/DocumentsModal").then(module => ({ default: module.DocumentsModal })));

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
  const { tasks, workers, connection } = hub;

  const projection = useWorkspaceStore((s) => s.layoutMode);
  const viewingSlots = useWorkspaceStore(s => s.layoutMode === "list" && s.slotsOpen);
  const setProjection = useWorkspaceStore((s) => s.setLayoutMode);
  const surface = useWorkspaceStore((s) => s.surface?.kind);
  const {
    navigation, readOnly, canWrite, chatOpen, closeSurface,
    fromWorkers, fromInbox, inspectingTask, setInspection, workersOpen, inspectSpace, closeWorkers,
    inbox, inboxEnabled, inboxOpen, inboxTarget, inboxMessageId, pendingCount,
  } = useWorkspaceReaders(hub, viewingSlots, surface);
  const openInbox = useWorkspaceStore((s) => s.openInbox);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const { reading, clearSelection, open: openTask } = navigation;
  const [inboxTaskContext, setInboxTaskContext] = useState<{ returnFocusRef: RefObject<HTMLButtonElement | null>; question?: string } | null>(null);
  const inboxTriggerRef = useRef<HTMLButtonElement>(null);
  const chatTriggerRef = useRef<HTMLButtonElement>(null);
  const docsTriggerRef = useRef<HTMLButtonElement>(null);
  const setPreviewTask = useWorkspaceStore((s) => s.setPreviewTask);
  const setEditingDocument = useWorkspaceStore((s) => s.setEditingDocument);
  const setDocumentsFullscreen = useWorkspaceStore((s) => s.setDocumentsFullscreen);
  const copyText = useWorkspaceNotices({
    notificationAlerts: hub.notificationAlerts ?? [], announcedNotifications, notify, inboxEnabled, openInbox, openTask,
  });

  useEffect(() => {
    if (!inboxEnabled && (inboxOpen || surface === "webhooks" || surface === "adminAccess" || surface === "workerApproval")) {
      closeSurface();
      if (fromInbox) void hub.selectTask(null);
    }
  }, [inboxEnabled, inboxOpen, fromInbox, closeSurface, hub.selectTask, surface]);
  const reset = useWorkspaceStore((s) => s.resetWorkspaceUi);
  useEffect(() => reset, [reset]);
  const stage = useRef<HTMLElement>(null);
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

  const { workspaceRef, history, historyOnly, historyOpen, setHistoryOpen, returnFromInbox, selectProjection } =
    useWorkspaceHistory(model, projection, setProjection, closeSurface);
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
  const inspect = useCallback((id: string) => navigation.open(id, projection === "list" ? "List" : "Topology"), [navigation.open, projection]);
  const selectSpace = (space: string) => {
    try {
      if (space !== ALL_TASKS) window.localStorage.setItem(LAST_SPACE_KEY, space);
      else window.localStorage.removeItem(LAST_SPACE_KEY);
    } catch {
      // Storage is best-effort.
    }
    if (source) closeSurface();
    changeSpace(space);
  };
  const locate = (id: string) => {
    clearStatuses();
    setPerspective("all");
    setFocusWorkerId(null);
    useWorkspaceStore.getState().locateTask(id);
  };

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

  const { rotateWorker, revokeWorker, approveWorker, updateWorker } =
    useWorkerCommandNotices(hub, notify);

  const urlActions = useMemo(
    () => ({ changeSpace, openOverlay, setLayoutMode: setProjection, openInbox, closeSurface, clearSelection }),
    [changeSpace, openOverlay, setProjection, openInbox, closeSurface, clearSelection],
  );
  useWorkspaceShortcuts({ atlasRef, selectProjection, historyOpen, filterApplied: statuses.size > 0, clearFilter, clearWorkspace: clearSelection });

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
    reading || workersOpen || surface === "list" || surface === "shortcuts" ||
    (surface && isSettingsSection(surface)),
  );
  const hasAdminModal = Boolean(surface && (isSettingsSection(surface) || surface === "shortcuts"));
  const atlasEmptyScopeValue = useMemo(() => ({
    currentSpace,
    snapshot: hub.snapshot,
    connected: connection === "connected",
    catalogReady: hub.spaces !== null && !hub.spacesError,
    showAllSpaces: () => {
      stage.current?.focus({ preventScroll: true });
      selectSpace(ALL_TASKS);
    },
  }), [currentSpace, hub.snapshot, connection, hub.spaces, hub.spacesError, selectSpace]);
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
      <DispatchProvider client={hub.clientRef.current} tasks={tasks} noticeTasks={model.scopedTasks} feed={feed} connected={connection === "connected"} inspect={inspect} byWorker={viewingSlots}>
      <ActivityUiCacheProvider>
        <WorkspaceUrlSync
          tasks={tasks}
          navigation={navigation}
          projection={projection}
          currentSpace={chatOpen ? drawerSpace ?? null : currentSpace}
          surface={surface}
          activeMsgId={surface === "chat" ? source?.id : surface === "inbox" ? inboxMessageId : undefined}
          actions={urlActions}
        />
        <div
          className="workspace-root"
          data-modal-open={hasModalOpen ? "true" : undefined}
          data-overlay-open={hasOverlayOpen ? "true" : undefined}
          data-drawer-open={hasDrawerOpen ? "true" : undefined}
          data-history-open={historyOpen ? "true" : undefined}
        >
          {/* Drafts can only be left through the document's guarded close action. */}
          <EditingDocumentInertShell>
            <a className="workspace-skip button" href="#workspace-content" onClick={event => {
              event.preventDefault();
              stage.current?.focus({ preventScroll: true });
            }}>Skip to workspace</a>
            <WorkspaceChrome
              historyOpen={historyOpen}
              client={hub.clientRef.current}
              readOnly={readOnly}
              connection={hub.connection}
              workers={workers}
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
              matchingCount={projection === "list" ? undefined : model.visibleTasks.length}
              tasksTruncated={hub.snapshot?.tasksTruncated}
              onSelectSpace={selectSpace}
              onSelectProjection={selectProjection}
            />

            <div className="workspace-notice-stack">
              <WorkspaceNotices hub={hub} />
              <DispatchNotices
                connected={connection === "connected"}
                showAttention={projection === "topology" && surface !== "documents" && !historyOpen}
              />
            </div>
          </EditingDocumentInertShell>
          <main id="workspace-content" ref={stage} tabIndex={-1} className="workspace-stage" aria-label="Workspace">
            {/* Keep the drawer's inert target stable when switching Spaces. */}
            <DocumentFullscreenSplit projection={projection}>
              <div className="workspace-task-surface">
                <AtlasEmptyScope value={atlasEmptyScopeValue}>
                  {/* Local camera, minimap search, staging and cursor belong to one Space. */}
                  <WorkspaceViewStack
                    key={currentSpace}
                    history={history}
                    historyOnly={historyOnly}
                    historyOpen={historyOpen}
                    onHistoryOpenChange={setHistoryOpen}
                    model={model}
                    reading={reading}
                    openTask={openTask}
                    clearSelection={clearSelection}
                    workspaceRef={workspaceRef}
                    atlasRef={atlasRef}
                    listTriggerRef={listTriggerRef}
                    relationTasks={tasks}
                  />
                </AtlasEmptyScope>
              </div>
            </DocumentFullscreenSplit>
            <Suspense fallback={loading}>
              {chatOpen && (
                <SpaceChatWorkbench key={drawerSpace} clientRef={hub.clientRef} spaceId={drawerSpace}
                  focusMessageId={source?.id} workers={workers} canPost={!readOnly && hub.adminAuthorization === "confirmed"} feed={feed}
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
          {hasAdminModal && (
            <WorkspaceAdminModals
              theme={theme}
              onChangeTheme={onChangeTheme}
              surface={surface}
              hub={hub}
              spaces={spaces}
              canWrite={canWrite}
              settingsTriggerRef={settingsTriggerRef}
              onClose={closeSurface}
              onCopyText={copyText}
            />
          )}
        </div>
      </ActivityUiCacheProvider>
      </DispatchProvider>
    </TaskCardFactsProvider>
  );
}

function WorkspaceUrlSync(props: Parameters<typeof useWorkspaceUrl>[0]) {
  useWorkspaceUrl(props);
  return null;
}

function EditingDocumentInertShell({ children }: { children: ReactNode }) {
  const editingDocument = useWorkspaceStore((s) => s.editingDocument);
  return <div className="contents" inert={editingDocument || undefined}>{children}</div>;
}

function DocumentFullscreenSplit({ projection, children }: { projection: string; children: ReactNode }) {
  const inert = useWorkspaceStore((s) => s.surface?.kind === "documents" && s.documentsFullscreen);
  return (
    <div className="workspace-split" data-view="board" data-projection={projection} inert={inert || undefined}>
      {children}
    </div>
  );
}
