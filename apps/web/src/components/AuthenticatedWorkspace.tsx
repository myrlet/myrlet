import { useCallback, useEffect, useRef, useState } from "react";

import { ALL_TASKS } from "../model/taskSpaces";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { ActivityUiCacheProvider } from "../state/ActivityUiCacheContext";
import type { Theme } from "../state/useAppearance";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { useWorkspaceShortcuts } from "../state/useWorkspaceShortcuts";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { AdminAccessPanel } from "./AdminAccessPanel";
import { CapabilitiesPanel } from "./CapabilitiesPanel";
import { SpacesPanel } from "./SpacesPanel";
import { useInbox } from "../state/useInbox";
import { InboxWorkbench } from "./InboxWorkbench";
import { TaskWorkbench } from "./TaskWorkbench";
import { PromptsModal } from "./prompts/PromptsModal";
import { RolesModal } from "./roles/RolesModal";
import { SchedulesModal } from "./schedules/SchedulesModal";
import { DocumentsModal } from "./documents/DocumentsModal";
import { SpaceChatWorkbench } from "./chat/SpaceChatWorkbench";
import { ShortcutsModal } from "./ShortcutsModal";

import type { TaskGraphControls } from "./TaskGraphView";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../model/workspaceMode";
import { WorkersWorkbench } from "./WorkersWorkbench";
import { switchCanvasLayout } from "./workspace/switchCanvasLayout";
import { useWorkerCommandNotices } from "./useWorkerCommandNotices";
import { WorkspaceChrome } from "./workspace/WorkspaceChrome";
import { WorkspaceViewStack } from "./workspace/WorkspaceViewStack";

interface AuthenticatedWorkspaceProps {
  readonly hub: WorkspaceHub;
  readonly baseUrl: string;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly notify: (message: string, tone?: "neutral" | "error") => void;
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
  const fromChat = reading?.origin === "Chat" || (inspectingTask && inspection?.origin === "Chat");
  const inboxEnabled = hub.adminAuthorization === "confirmed";
  const inboxOpen = surface === "inbox" || fromInbox;
  const chatOpen = surface === "chat" || fromChat;
  const inbox = useInbox(inboxEnabled ? hub.clientRef.current : null, hub.inboxRevision, inboxOpen, hub.failSession);
  const inboxTriggerRef = useRef<HTMLButtonElement>(null);
  const chatTriggerRef = useRef<HTMLButtonElement>(null);
  const docsTriggerRef = useRef<HTMLButtonElement>(null);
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
  const metricsVisible = (inspectingTask && !fromWorkers) || surface === "workers" || (!surface && projection === "workers");
  const { connection, lastSyncedAtMs, refreshSnapshot } = hub;
  useEffect(() => {
    if (!metricsVisible || connection !== "connected" || lastSyncedAtMs == null || !workers.some(w => w.online)) return;
    const timer = window.setTimeout(() => {
      if (!document.hidden) void refreshSnapshot();
    }, Math.max(0, 10_000 - (Date.now() - lastSyncedAtMs)));
    return () => window.clearTimeout(timer);
  }, [metricsVisible, connection, lastSyncedAtMs, workers, refreshSnapshot]);
  const inspectSpace = useWorkspaceStore(s => s.surface?.kind === "workers" ? s.surface.spaceId : undefined);
  const inboxTaskId = useWorkspaceStore((s) => (s.surface?.kind === "inbox" ? s.surface.taskId ?? null : null));
  const openInbox = useWorkspaceStore((s) => s.openInbox);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);
  useEffect(() => {
    if (!inboxEnabled && inboxOpen) {
      closeSurface();
      if (fromInbox) void hub.selectTask(null);
    }
  }, [inboxEnabled, inboxOpen, fromInbox, closeSurface, hub.selectTask]);
  const reset = useWorkspaceStore((s) => s.resetWorkspaceUi);
  useEffect(() => reset, [reset]);
  const workspaceRef = useRef<HTMLDivElement>(null);
  const selectProjection = useCallback(
    (next: WorkspaceProjection) => {
      const current = useWorkspaceStore.getState().layoutMode;
      switchCanvasLayout(workspaceRef.current, next === current ? undefined : () => setProjection(next));
    },
    [setProjection],
  );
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

  useWorkspaceShortcuts({ atlasRef, filterApplied: statuses.size > 0, clearFilter, clearWorkspace: clearSelection });

  /* ------------------------------ Render ------------------------------- */

  // Keep the originating reader mounted underneath the inspector so its tab,
  // relation trail, scroll position and focus target survive a round trip.
  const taskPanel = reading && (
    <TaskWorkbench
      hub={hub}
      nav={navigation}
      onCopyText={copyText}
      fallbackRef={listTriggerRef}
      onInspectWorkers={() => fromWorkers ? clearSelection() : setInspection(reading)}
    />
  );
  const workersPanel = workersOpen ? (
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
      {fromWorkers && taskPanel}
    </WorkersWorkbench>
  ) : null;

  const focusWorkerToken = focusWorkerName === null ? null : `${focusWorkerName} · ${model.visibleTasks.length}`;

  return (
    <TaskCardFactsProvider
      workers={workers}
      tasks={tasks}
      graph={model.graph}
      readingId={reading?.id}
      tree={hub.selectedTree?.tasks}
      selected={hub.selectedTask}
      client={hub.clientRef.current}
      invalidateCardsRef={hub.invalidateCardsRef}
      inboxSummaryByTask={inbox.summaryByTask}
      onOpenInboxForTask={inboxEnabled ? (taskId) => openInbox(taskId) : undefined}
    >
      <ActivityUiCacheProvider>
        <div className="workspace-root" data-hub-offline={hub.connection !== "connected" ? "true" : undefined}>
          <WorkspaceChrome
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
            totalTaskCount={allTasksCount}
            matchingCount={projection === "workers" ? undefined : model.visibleTasks.length}
            tasksTruncated={hub.snapshot?.tasksTruncated}
            onSelectSpace={changeSpace}
            spacesError={hub.spacesError}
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
              <button type="button" className="button button-sm button-ghost" onClick={hub.clearLogoutError}>
                Dismiss
              </button>
            </div>
          )}

          <WorkspaceViewStack
            model={model}
            nav={navigation}
            workspaceRef={workspaceRef}
            atlasRef={atlasRef}
            listTriggerRef={listTriggerRef}
            relationTasks={tasks}
          />
          {!fromWorkers && !fromInbox && !fromChat && taskPanel}
          {chatOpen && (
            <SpaceChatWorkbench
              clientRef={hub.clientRef}
              spaces={spaces}
              currentSpace={currentSpace}
              tasks={tasks}
              workers={workers}
              canPost={hub.adminAuthorization === "confirmed"}
              fallbackRef={chatTriggerRef}
              onOpenTask={(id) => navigation.open(id, "Chat")}
              onOpenInbox={() => openOverlay("inbox")}
              onClose={closeSurface}
            >
              {fromChat && !fromWorkers && taskPanel}
            </SpaceChatWorkbench>
          )}
          {inboxEnabled && inboxOpen && (
            <InboxWorkbench
              inbox={inbox}
              workers={workers}
              tasks={tasks}
              connected={hub.connection === "connected"}
              focusTaskId={inboxTaskId}
              fallbackRef={inboxTriggerRef}
              onOpenTask={id => navigation.open(id, "Inbox")}
              onClose={closeSurface}
            >
              {fromInbox && !fromWorkers && taskPanel}
            </InboxWorkbench>
          )}
          {workersPanel}
          {surface === "prompts" ? (
            <PromptsModal
              refreshRevision={hub.refreshRevision}
              clientRef={hub.clientRef}
              spaces={spaces}
              workers={workers}
              returnFocusRef={settingsTriggerRef}
              onClose={closeSurface}
              onCopyText={copyText}
            />
          ) : null}

          {surface === "roles" ? (
            <RolesModal
              clientRef={hub.clientRef}
              spaces={spaces}
              workers={workers}
              capabilities={hub.capabilities.capabilities ?? []}
              canManage={hub.adminAuthorization === "confirmed"}
              returnFocusRef={settingsTriggerRef}
              onClose={closeSurface}
              onCopyText={copyText}
            />
          ) : null}

          {surface === "schedules" ? (
            <SchedulesModal
              clientRef={hub.clientRef}
              spaces={spaces}
              canManage={hub.adminAuthorization === "confirmed"}
              returnFocusRef={settingsTriggerRef}
              onClose={closeSurface}
            />
          ) : null}

          {surface === "documents" ? (
            <DocumentsModal
              clientRef={hub.clientRef}
              spaces={spaces}
              currentSpace={currentSpace}
              workers={workers}
              canManage={hub.adminAuthorization === "confirmed"}
              returnFocusRef={docsTriggerRef}
              onClose={closeSurface}
              onCopyText={copyText}
            />
          ) : null}

          <CapabilitiesPanel
            open={surface === "capabilities"}
            onClose={closeSurface}
            capabilities={hub.capabilities}
            canManage={hub.adminAuthorization === "confirmed"}
            returnFocusRef={settingsTriggerRef}
          />

          <SpacesPanel
            revision={hub.spaceRevision}
            open={surface === "spaces"}
            onClose={closeSurface}
            client={hub.clientRef.current}
            canManage={hub.adminAuthorization === "confirmed"}
            onMutated={() => void hub.refreshSnapshot()}
            returnFocusRef={settingsTriggerRef}
          />

          <AdminAccessPanel
            revision={hub.accessRevision}
            open={surface === "adminAccess"}
            onClose={closeSurface}
            client={hub.clientRef.current}
            returnFocusRef={settingsTriggerRef}
          />

          <ShortcutsModal
            open={surface === "shortcuts"}
            onClose={closeSurface}
            returnFocusRef={settingsTriggerRef}
          />
        </div>
      </ActivityUiCacheProvider>
    </TaskCardFactsProvider>
  );
}
