/** Workspace navigation chrome: one navigation row with brand, Space scope, projection switcher, filters, fleet, List, and Settings. */

import { IconButton } from "../../shared/ui/Button";
import { GlidingPill } from "../../shared/ui/GlidingPill";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { BookOpen, CircleAlert, GitBranch, Inbox, Layers, MessageSquare, Search, Server, WifiOff } from "lucide-react";
import { useRef } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

import { isWorkerOnline } from "../../model/workerPresence";
import type { HubClient } from "../../api/client";
import type { WorkerRecord, SecurityTrustSettings, SnapshotTaskSummary, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import { ALL_TASKS, type TaskSpaceSummary } from "../../model/taskSpaces";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import type { Theme } from "../../state/useAppearance";
import type { ConnectionStatus } from "../../state/useHub";
import { FilterPopover, LeftIsland, RightIsland } from "../CanvasIslands";
import { useDispatchFacts } from "../../state/DispatchContext";
import { slotMix } from "../../model/dispatch";
import { TASK_STATUS_META, formatCount } from "../../format";
import { Kbd } from "../Kbd";
import { TaskStatusIcon } from "../StatusBadge";
import { SpacePicker } from "../SpacePicker";
import { RunningNowPill } from "./RunningNowPill";
import { TelemetryRibbon } from "./TelemetryRibbon";

const FINDER_SHORTCUT = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘K" : "Ctrl+K";
const QUICK_STATUSES = ["running", "held", "idle"] as const;

const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "Hub live",
  connecting: "Connecting…",
  reconnecting: "Reconnecting…",
  disconnected: "Disconnected",
};

/** Projection order is the tab order; Arrow keys wrap at each end. */
const PROJECTIONS: readonly { readonly id: WorkspaceProjection; readonly label: string }[] = [
  { id: "topology", label: "Topology" },
  { id: "workers", label: "By Worker" },
];

export interface WorkspaceChromeProps {
  readonly client?: HubClient | null;
  readonly canInspectWebhooks?: boolean;
  readonly connection: ConnectionStatus;
  readonly workers: readonly WorkerRecord[];
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  /** A logout request is outstanding; the sign-out action stays disabled. */
  readonly disconnectPending?: boolean;
  readonly settings: SecurityTrustSettings | null;
  readonly settingsBusy: boolean;
  readonly settingsError: string | null;
  readonly onChangeSecurityTrust: (request: UpdateSecurityTrustRequest) => Promise<void>;
  readonly settingsTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly inboxTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly chatTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly docsTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly hasUnread?: boolean;
  readonly pendingCount?: number;
  readonly listTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly perspective: TaskPerspective;
  readonly activeCount: number;
  readonly onSelectPerspective: (perspective: TaskPerspective) => void;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly statusCounts: Readonly<Record<TaskStatus, number>>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly onClearStatuses: () => void;
  readonly archivedCount?: number;
  readonly workerToken: string | null;
  readonly onClearWorker: () => void;
  readonly onClearIsolation: () => void;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly currentSpace: string | null;
  readonly scopedTasks: readonly SnapshotTaskSummary[];
  readonly matchingCount?: number;
  readonly tasksTruncated?: boolean;
  readonly totalTaskCount: number;
  readonly onSelectSpace: (space: string) => void;
  readonly spacesError: string | null;
  readonly historyOpen?: boolean;
  readonly onSelectProjection: (projection: WorkspaceProjection) => void;
}

export function WorkspaceChrome({
  client,
  canInspectWebhooks,
  connection,
  workers,
  theme,
  onChangeTheme,
  onDisconnect,
  disconnectPending,
  settings,
  settingsBusy,
  settingsError,
  onChangeSecurityTrust,
  settingsTriggerRef,
  listTriggerRef,
  inboxTriggerRef,
  chatTriggerRef,
  docsTriggerRef,
  hasUnread,
  pendingCount = 0,
  perspective,
  activeCount,
  onSelectPerspective,
  statuses,
  statusCounts,
  onToggleStatus,
  onClearStatuses,
  archivedCount = 0,
  workerToken,
  onClearWorker,
  onClearIsolation,
  spaces,
  currentSpace,
  scopedTasks,
  totalTaskCount,
  matchingCount,
  tasksTruncated,
  onSelectSpace,
  spacesError,
  onSelectProjection, historyOpen = false,
}: WorkspaceChromeProps) {
  const panel = useWorkspaceStore(s => s.surface?.kind);
  const listOpen = panel === "list";
  const documentsOpen = panel === "documents";
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const isolated = useWorkspaceStore((s) => s.isolated);
  const openWorkers = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const onToggleWorkers = () => openWorkers();
  const workerSlotsActive = projection === "workers";
  const { tasks } = useDispatchFacts();
  const mix = slotMix(workers, tasks);
  const onlineWorkerCount = workers.filter(isWorkerOnline).length;
  const workerTotalLabel = `${onlineWorkerCount}/${workers.length}`;
  const offlineCount = workers.filter(w => w.approval === "approved" && !w.online && !w.revoked).length;
  const pendingWorkerCount = workers.filter((w) => !w.revoked && w.approval === "pending").length;
  const slotLabel = mix.slots ? `${mix.occupied}/${mix.slots} slots occupied` : "Slot capacity unavailable";
  const pendingLabel = pendingWorkerCount > 0 ? ` · ${pendingWorkerCount} pending approval` : "";
  const workerTooltip = `${CONNECTION_LABELS[connection]} · ${workerTotalLabel} Workers online · ${slotLabel}${pendingLabel}${mix.slots ? ` · ${mix.label}` : ""}`;
  const nonHealthy = connection !== "connected";
  const scope = currentSpace === ALL_TASKS ? "All Tasks"
    : spaces.find(space => space.id === currentSpace)?.name ?? currentSpace ?? "No Space";

  /* Roving tabindex: the selected tab is the only stop; Arrow keys move
     selection and focus together, Home/End jump to either end. */
  const projectionRefs = useRef(new Map<WorkspaceProjection, HTMLButtonElement>());
  const onProjectionKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (!isPlainKey(event)) return;
    const keys = ["ArrowRight", "ArrowLeft", "Home", "End"];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    // Keyboard focus can already be on the next tab while the previous
    // view transition is still waiting for its first frame.
    const focused = PROJECTIONS.findIndex(entry => projectionRefs.current.get(entry.id) === event.target);
    const currentIndex = focused >= 0 ? focused : PROJECTIONS.findIndex(entry => entry.id === projection);
    const nextIndex =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? PROJECTIONS.length - 1
          : (currentIndex + (event.key === "ArrowRight" ? 1 : -1) + PROJECTIONS.length) % PROJECTIONS.length;
    const next = PROJECTIONS[nextIndex];
    if (next === undefined) return;
    onSelectProjection(next.id);
    projectionRefs.current.get(next.id)?.focus();
  };

  return (
    <header className="workspace-chrome" aria-label="Workspace navigation">
      <div className="workspace-bar">
        <div className="dock-scope">
        <div className="workspace-bar-left">
          <LeftIsland />
          <span className="workspace-nav-slash" aria-hidden="true">
            /
          </span>
          <div className="workspace-filter-scope">
            <SpacePicker
              spaces={spaces}
              currentSpace={currentSpace}
              totalTaskCount={totalTaskCount}
              matchingCount={matchingCount}
              tasksTruncated={tasksTruncated}
              onSelectSpace={onSelectSpace}
            />
          </div>
        </div>
        {!workerSlotsActive && !documentsOpen && (
          <div className="workspace-quick" role="group" aria-label="Canvas filters">
            {QUICK_STATUSES.map(status => {
              const count = statusCounts[status];
              const selected = statuses.has(status);
              if (!count && !selected) return null;
              const label = TASK_STATUS_META[status].label;
              return (
                <button key={status} type="button" className="quick-status" aria-pressed={selected}
                  aria-label={`${label} ${formatCount(count)}`} onClick={() => onToggleStatus(status)}
                  title={`${selected ? "Remove" : "Add"} ${label} filter`}>
                  <TaskStatusIcon status={status} size={15} />
                  {label} <strong>{formatCount(count)}</strong>
                </button>
              );
            })}
            <FilterPopover
              perspective={perspective}
              activeCount={activeCount}
              onSelectPerspective={onSelectPerspective}
              statuses={statuses}
              statusCounts={statusCounts}
              onToggleStatus={onToggleStatus}
              onClearStatuses={onClearStatuses}
              archivedCount={archivedCount}
              workerToken={workerToken}
              onClearWorker={onClearWorker}
              isolated={isolated}
              onClearIsolation={onClearIsolation}
            />
          </div>
        )}
        </div>
        <div
          className="projection-switch"
          role="tablist"
          aria-label="Workspace projection"
          data-active-projection={documentsOpen || historyOpen ? undefined : projection}
          onKeyDown={onProjectionKeyDown}
        >
          <GlidingPill activeKey={documentsOpen || historyOpen ? null : projection} />
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("topology");
              else projectionRefs.current.set("topology", element);
            }}
            type="button"
            role="tab"
            aria-label="Topology"
            aria-selected={!documentsOpen && !historyOpen && projection === "topology"}
            tabIndex={projection === "topology" ? 0 : -1}
            className="projection-switch-btn"
            title="Topology"
            data-active={!documentsOpen && !historyOpen && projection === "topology"}
            onClick={() => onSelectProjection("topology")}
          >
            <GitBranch size={16} strokeWidth={1.75} aria-hidden="true" />
            <span>Topology</span>
          </button>
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("workers");
              else projectionRefs.current.set("workers", element);
            }}
            type="button"
            role="tab"
            aria-label="By Worker"
            aria-selected={!documentsOpen && !historyOpen && projection === "workers"}
            tabIndex={projection === "workers" ? 0 : -1}
            className="projection-switch-btn"
            title={workerTooltip}
            aria-description={workerTooltip}
            data-active={!documentsOpen && !historyOpen && projection === "workers"}
            onClick={() => onSelectProjection("workers")}
          >
            <Layers size={16} strokeWidth={1.75} aria-hidden="true" />
            <span>By Worker</span>
          </button>
        </div>
        <div className="workspace-bar-right">
          <RunningNowPill tasks={scopedTasks} scope={scope} />
          <button
            type="button"
            className="workspace-bar-action fleet-trigger tabular"
            title={workerTooltip}
            aria-label={`Workers ${workerTotalLabel} · ${slotLabel}${nonHealthy ? " · Last reported" : ""}`}
            aria-haspopup="dialog"
            onClick={onToggleWorkers}
          >
            <span className="connection-dot" data-state={nonHealthy ? "unknown" : onlineWorkerCount ? "online" : "offline"} />
            <Server className="fleet-trigger-icon" size={13} aria-hidden />
            {offlineCount && !nonHealthy ? <>{offlineCount} <span className="fleet-label">{offlineCount === 1 ? "worker" : "workers"} offline</span></> : <><span>Workers</span> {workerTotalLabel}</>}
          </button>
          <TelemetryRibbon
            mix={mix}
            tasks={scopedTasks}
            scope={scope}
            stale={nonHealthy}
          />
          <div className="mode-switch" role="group" aria-label="Task list panel">
            <button
              ref={listTriggerRef}
              type="button"
              className="mode-switch-btn mode-switch-list"
              aria-label="Search tasks"
              aria-keyshortcuts="Meta+k Control+k"
              aria-haspopup="dialog"
              data-active={listOpen}
              aria-pressed={listOpen}
              title={`${listOpen ? "Close task list" : "Search tasks"} (${FINDER_SHORTCUT})`}
              onClick={() => listOpen ? closeSurface() : openOverlay("list")}
            >
              <Search size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>Search</span>
              <Kbd decorative>{FINDER_SHORTCUT}</Kbd>
            </button>
          </div>

          {chatTriggerRef && (
            <IconButton
              ref={chatTriggerRef}
              className="drawer-trigger"
              title="Space Chat"
              label="Space Chat"
              aria-haspopup="dialog"
              aria-expanded={panel === "chat"} onClick={() => panel === "chat" ? closeSurface() : openOverlay("chat")}
            >
              <MessageSquare size={15} strokeWidth={1.8} aria-hidden />
            </IconButton>
          )}
          {docsTriggerRef && (
            <IconButton
              ref={docsTriggerRef}
              className="drawer-trigger"
              title="Board & Memory"
              label="Board and Memory"
              aria-expanded={documentsOpen} onClick={() => documentsOpen ? closeSurface() : openOverlay("documents")}
            >
              <BookOpen size={15} strokeWidth={1.8} aria-hidden />
            </IconButton>
          )}
          {inboxTriggerRef && (
            <IconButton ref={inboxTriggerRef} className="inbox-trigger"
              title={pendingCount ? `Inbox · ${pendingCount} pending` : hasUnread ? "Inbox · Unread messages" : "Inbox"} label="Inbox"
              aria-description={pendingCount ? `${pendingCount} pending decisions` : hasUnread ? "Unread messages" : undefined} aria-haspopup="dialog"
              data-unread={(!pendingCount && hasUnread) || undefined} data-pending={pendingCount || undefined} aria-expanded={panel === "inbox"} onClick={() => panel === "inbox" ? closeSurface() : openOverlay("inbox")}>
              <Inbox size={16} strokeWidth={1.8} aria-hidden />
              {!!pendingCount && <><span className="dock-inbox-label">Inbox</span><strong className="dock-badge">{formatCount(pendingCount)}</strong></>}
            </IconButton>
          )}
          <RightIsland
            client={client}
            onOpenWebhooks={canInspectWebhooks ? () => openOverlay("webhooks") : undefined}
            theme={theme}
            onChangeTheme={onChangeTheme}
            onDisconnect={onDisconnect}
            disconnectPending={disconnectPending}
            onOpenShortcuts={() => openOverlay("shortcuts")}
            onOpenWorkers={onToggleWorkers}
            onOpenSpaces={() => openOverlay("spaces")}
            onOpenPrompts={() => openOverlay("prompts")}
            onOpenRoles={() => openOverlay("roles")}
            onOpenSchedules={() => openOverlay("schedules")}
            onOpenDocuments={() => openOverlay("documents")}
            onOpenChat={() => openOverlay("chat")}
            onOpenCapabilities={() => openOverlay("capabilities")}
            onOpenAdminAccess={() => openOverlay("adminAccess")}
            settings={settings}
            settingsBusy={settingsBusy}
            settingsError={settingsError}
            onChangeSecurityTrust={onChangeSecurityTrust}
            settingsTriggerRef={settingsTriggerRef}
          />
        </div>
      </div>
      {(nonHealthy || spacesError) && (
        <div className="workspace-notices" role="status">
          {nonHealthy && (
            <span className="workspace-health" data-state={connection}>
              <WifiOff size={13} aria-hidden />
              {CONNECTION_LABELS[connection]} Showing last known data
            </span>
          )}
          {spacesError && (
            <span className="workspace-catalog-error" title={spacesError}>
              <CircleAlert size={13} aria-hidden />
              Space catalog unavailable. Showing Task Spaces.
            </span>
          )}
        </div>
      )}
    </header>
  );
}
