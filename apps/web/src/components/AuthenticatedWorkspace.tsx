import { useCallback, useEffect, useRef } from "react";

import { workerLabel } from "../model/workerPresence";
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
import { TaskWorkbench } from "./TaskWorkbench";
import { PromptsModal } from "./prompts/PromptsModal";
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

  const setMode = useWorkspaceStore((s) => s.setMode);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const setProjection = useWorkspaceStore((s) => s.setLayoutMode);
  const workersOpen = useWorkspaceStore((s) => s.workersWorkbenchOpen);
  const taskOpen = useWorkspaceStore((s) => s.taskWorkbenchOpen);
  const promptsOpen = useWorkspaceStore((s) => s.promptsOpen);
  const capabilitiesOpen = useWorkspaceStore((s) => s.capabilitiesOpen);
  const adminAccessOpen = useWorkspaceStore((s) => s.adminAccessOpen);
  const shortcutsOpen = useWorkspaceStore((s) => s.shortcutsOpen);
  const setOverlay = useWorkspaceStore((s) => s.setOverlay);
  const closeWorkers = useWorkspaceStore((s) => s.closeWorkersWorkbench);
  const reset = useWorkspaceStore((s) => s.resetWorkspaceUi);
  useEffect(() => reset, [reset]);
  const promptsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const workspaceRef = useRef<HTMLDivElement>(null);
  const selectProjection = useCallback(
    (next: WorkspaceProjection) => {
      if (next === projection) return;
      switchCanvasLayout(workspaceRef.current, () => {
        setProjection(next);
      });
    },
    [projection, setProjection],
  );
  // Both inventory surfaces observe the same latest sample and SSE invalidations.
  const setMetricsVisible = hub.setMetricsVisible;
  useEffect(() => {
    setMetricsVisible?.(workersOpen || projection === "workers");
  }, [setMetricsVisible, workersOpen, projection]);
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
    scopedTasks,
    allTasksCount,
    perspective,
    setPerspective,
    statuses,
    toggleStatus,
    clearStatuses,
    archivedCount,
    perspectiveCounts,
    activeCount,
    focusWorkerId,
    setFocusWorkerId,
    changeSpace,
    clearFilter,
    focusWorker,
    focusWorkerTaskCount,
  } = model;

  /* ------------------------------ Selection ---------------------------- */

  const navigation = useWorkspaceNavigation(hub.selectedTaskId, hub.selectTask);
  const { reading, clearSelection } = navigation;
  const focusWorkerTasks = (id: string) => {
    clearStatuses();
    setPerspective("all");
    setSpace(ALL_TASKS);
    setMode("list");
    setFocusWorkerId(id);
    closeWorkers();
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

  const workersPanel = workersOpen ? (
    <WorkersWorkbench
      /* Administration belongs to the Admin principal only. An Owner-tier
         credential can hold a read-only session, and a transient policy-read
         failure proves nothing: fail closed until the Admin-only read succeeds. */
      canManage={hub.adminAuthorization === "confirmed"}
      returnFocusRef={settingsTriggerRef}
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
      onSelectTask={(id, order) => {
        closeWorkers();
        navigation.open(id, projection === "workers" ? "By Worker" : "Topology", order);
      }}
      onFocusWorker={(workerId) => {
        focusWorkerTasks(workerId);
      }}
      onCopyText={copyText}
    />
  ) : null;

  /* The token states the Worker's readable name (workerLabel falls back to a
     short id), never the raw identifier. */
  const focusWorkerToken =
    focusWorkerId === null || focusWorker === null ? null : `${workerLabel(focusWorker)} · ${focusWorkerTaskCount}`;

  return (
    <TaskCardFactsProvider
      workers={workers}
      tasks={scopedTasks}
      graphTasks={tasks}
      selected={hub.selectedTask}
      client={hub.clientRef.current}
    >
      <ActivityUiCacheProvider>
        <div className="workspace-root" data-hub-offline={hub.connection !== "connected" ? "true" : undefined}>
          <WorkspaceChrome
            connection={hub.connection}
            workers={workers}
            promptsTriggerRef={promptsTriggerRef}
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
            onClearIsolation={() => atlasRef.current?.isolateSelected()}
            spaces={spaces}
            currentSpace={currentSpace}
            totalTaskCount={allTasksCount}
            matchingCount={projection === "workers" ? undefined : model.focusFilteredTasks.length}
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
          {taskOpen && reading && (hub.selectedTaskId || hub.detailError) && (
            <TaskWorkbench
              hub={hub}
              nav={navigation}
              onCopyText={copyText}
              fallbackRef={listTriggerRef}
              onInspectWorkers={() => {
                clearSelection();
                selectProjection("workers");
              }}
            />
          )}
          {workersPanel}
          {promptsOpen ? (
            <PromptsModal
              clientRef={hub.clientRef}
              spaces={spaces}
              workers={workers}
              returnFocusRef={promptsTriggerRef}
              onClose={() => setOverlay("promptsOpen", false)}
              onCopyText={copyText}
            />
          ) : null}

          <CapabilitiesPanel
            open={capabilitiesOpen}
            onClose={() => setOverlay("capabilitiesOpen", false)}
            capabilities={hub.capabilities}
            canManage={hub.adminAuthorization === "confirmed"}
            returnFocusRef={settingsTriggerRef}
          />

          <AdminAccessPanel
            open={adminAccessOpen}
            onClose={() => setOverlay("adminAccessOpen", false)}
            client={hub.clientRef.current}
            returnFocusRef={settingsTriggerRef}
          />

          <ShortcutsModal
            open={shortcutsOpen}
            onClose={() => setOverlay("shortcutsOpen", false)}
            returnFocusRef={settingsTriggerRef}
          />
        </div>
      </ActivityUiCacheProvider>
    </TaskCardFactsProvider>
  );
}
