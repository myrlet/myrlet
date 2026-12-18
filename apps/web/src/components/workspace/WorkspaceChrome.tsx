/** Workspace navigation chrome: one 48px row with brand, Space scope, projection switcher, filters, fleet, List, and Settings. */

import { isPlainKey } from "../../shared/ui/isPlainKey";
import { BookOpen, CircleAlert, GitBranch, Inbox, Layers, LayoutGrid, ListTree, MessageSquare, Server, WifiOff, Workflow } from "lucide-react";
import { useRef } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

import { isWorkerOnline, isWorkerSchedulable } from "../../model/workerPresence";
import type { WorkerRecord, SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import type { Theme } from "../../state/useAppearance";
import type { ConnectionStatus } from "../../state/useHub";
import { FilterPopover, LeftIsland, RightIsland } from "../CanvasIslands";
import { CapacityBar } from "../workers/SlotBar";
import { SpacePicker } from "../SpacePicker";

const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "Hub live",
  connecting: "Connecting…",
  reconnecting: "Reconnecting…",
  disconnected: "Disconnected",
};

/** Projection order is the tab order; Arrow keys wrap at each end. */
const PROJECTIONS: readonly { readonly id: WorkspaceProjection; readonly label: string }[] = [
  { id: "topology", label: "Topology" },
  { id: "flow", label: "Flow" },
  { id: "board", label: "Board" },
  { id: "workers", label: "By Worker" },
];

export interface WorkspaceChromeProps {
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
  readonly matchingCount?: number;
  readonly tasksTruncated?: boolean;
  readonly totalTaskCount: number;
  readonly onSelectSpace: (space: string) => void;
  readonly spacesError: string | null;
  readonly onSelectProjection: (projection: WorkspaceProjection) => void;
}

export function WorkspaceChrome({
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
  totalTaskCount,
  matchingCount,
  tasksTruncated,
  onSelectSpace,
  spacesError,
  onSelectProjection,
}: WorkspaceChromeProps) {
  const listOpen = useWorkspaceStore((s) => s.surface?.kind === "list");
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const isolated = useWorkspaceStore((s) => s.isolated);
  const openWorkers = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const onToggleWorkers = () => openWorkers();
  const workerSlotsActive = projection === "workers";
  const online = workers.filter(isWorkerOnline);
  const onlineWorkerCount = online.length;
  const totalWorkerCount = workers.length;
  const pendingWorkerCount = workers.filter((w) => !w.revoked && w.approval === "pending").length;
  const reported = online.filter((w) => isWorkerSchedulable(w) && w.inventory != null);
  const occupiedSlotCount = reported.reduce((sum, w) => sum + Math.min(w.activeTasks, w.inventory!.slots), 0);
  const totalSlotCount = reported.reduce((sum, w) => sum + w.inventory!.slots, 0);
  const workerTotalLabel = `${onlineWorkerCount}/${totalWorkerCount}`;
  const slotLabel = reported.length ? `${occupiedSlotCount}/${totalSlotCount} slots occupied` : "Slot capacity unavailable";
  const pendingLabel = pendingWorkerCount > 0 ? ` · ${pendingWorkerCount} pending approval` : "";
  const workerTooltip = `${CONNECTION_LABELS[connection]} · ${onlineWorkerCount}/${totalWorkerCount} Workers online · ${slotLabel}${pendingLabel}`;
  const nonHealthy = connection !== "connected";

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
        <div
          className="projection-switch"
          role="tablist"
          aria-label="Workspace projection"
          data-active-projection={projection}
          onKeyDown={onProjectionKeyDown}
        >
          <span className="projection-switch-thumb" aria-hidden="true" data-projection={projection} />
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("topology");
              else projectionRefs.current.set("topology", element);
            }}
            type="button"
            role="tab"
            aria-label="Topology"
            aria-selected={projection === "topology"}
            tabIndex={projection === "topology" ? 0 : -1}
            className="projection-switch-btn"
            title="Topology"
            data-active={projection === "topology"}
            onClick={() => onSelectProjection("topology")}
          >
            <GitBranch size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Topology</span>
          </button>
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("flow");
              else projectionRefs.current.set("flow", element);
            }}
            type="button"
            role="tab"
            aria-label="Flow"
            aria-selected={projection === "flow"}
            tabIndex={projection === "flow" ? 0 : -1}
            className="projection-switch-btn"
            title="Flow · 1:1 Active dependency pipelines"
            data-active={projection === "flow"}
            onClick={() => onSelectProjection("flow")}
          >
            <Workflow size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Flow</span>
          </button>
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("board");
              else projectionRefs.current.set("board", element);
            }}
            type="button"
            role="tab"
            aria-label="Board"
            aria-selected={projection === "board"}
            tabIndex={projection === "board" ? 0 : -1}
            className="projection-switch-btn"
            title="Board · Status & attention bands with dependency trace"
            data-active={projection === "board"}
            onClick={() => onSelectProjection("board")}
          >
            <LayoutGrid size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Board</span>
          </button>
          <button
            ref={(element) => {
              if (element === null) projectionRefs.current.delete("workers");
              else projectionRefs.current.set("workers", element);
            }}
            type="button"
            role="tab"
            aria-label="By Worker"
            aria-selected={projection === "workers"}
            tabIndex={projection === "workers" ? 0 : -1}
            className="projection-switch-btn"
            title={workerTooltip}
            aria-description={workerTooltip}
            data-active={projection === "workers"}
            onClick={() => onSelectProjection("workers")}
          >
            <Layers size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>By Worker</span>
          </button>
        </div>
        <div className="workspace-bar-right">
          <button
            type="button"
            className="workspace-bar-action fleet-trigger tabular rounded-full border border-line bg-well"
            title={workerTooltip}
            aria-label={`Workers ${workerTotalLabel} · ${slotLabel}${nonHealthy ? " · Last reported" : ""}`}
            aria-haspopup="dialog"
            onClick={onToggleWorkers}
          >
            <span className="connection-dot" data-state={nonHealthy ? "unknown" : onlineWorkerCount ? "online" : "offline"} />
            <Server className="fleet-trigger-icon" size={13} aria-hidden />
            <span>Workers</span> {workerTotalLabel}{" "}
            <span className="fleet-occupancy">
              {reported.length ? (
                <>
                  <CapacityBar compact occupied={occupiedSlotCount} slots={totalSlotCount} />
                  {occupiedSlotCount}/{totalSlotCount} slots
                </>
              ) : "Slots —"}
            </span>
          </button>
          {!workerSlotsActive && (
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
          )}

          <div className="mode-switch" role="group" aria-label="Task list panel">
            <button
              ref={listTriggerRef}
              type="button"
              className="mode-switch-btn mode-switch-list"
              aria-label="List"
              data-active={listOpen}
              aria-pressed={listOpen}
              title={listOpen ? "Hide Task list panel (⌘K)" : "Show Task list panel (⌘K)"}
              onClick={() => listOpen ? closeSurface() : openOverlay("list")}
            >
              <ListTree size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>List</span>
            </button>
          </div>

          {chatTriggerRef && (
            <button
              type="button"
              ref={chatTriggerRef}
              className="icon-button"
              title="Space Chat"
              aria-label="Space Chat"
              aria-haspopup="dialog"
              onClick={() => openOverlay("chat")}
            >
              <MessageSquare size={15} strokeWidth={1.8} aria-hidden />
            </button>
          )}
          {docsTriggerRef && (
            <button
              type="button"
              ref={docsTriggerRef}
              className="icon-button"
              title="Board & Memory"
              aria-label="Board and Memory"
              aria-haspopup="dialog"
              onClick={() => openOverlay("documents")}
            >
              <BookOpen size={15} strokeWidth={1.8} aria-hidden />
            </button>
          )}
          {inboxTriggerRef && (
            <button type="button" ref={inboxTriggerRef} className="icon-button inbox-trigger"
              title={hasUnread ? "Inbox · Unread messages" : "Inbox"} aria-label="Inbox"
              aria-description={hasUnread ? "Unread messages" : undefined} aria-haspopup="dialog"
              data-unread={hasUnread || undefined} onClick={() => openOverlay("inbox")}>
              <Inbox size={16} strokeWidth={1.8} aria-hidden />
            </button>
          )}
          <RightIsland
            theme={theme}
            onChangeTheme={onChangeTheme}
            onDisconnect={onDisconnect}
            disconnectPending={disconnectPending}
            onOpenShortcuts={() => openOverlay("shortcuts")}
            onOpenWorkers={onToggleWorkers}
            onOpenSpaces={() => openOverlay("spaces")}
            onOpenPrompts={() => openOverlay("prompts")}
            onOpenRoles={() => openOverlay("roles")}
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
