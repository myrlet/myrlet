/** Workspace navigation chrome: one 48px row with brand, Space scope, projection switcher, filters, fleet, Prompts, List, and Settings. */

import { Kbd } from "../Kbd";
import { BookText, GitBranch, Layers, ListTree, SlidersHorizontal } from "lucide-react";
import { useRef } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

import { isWorkerOnline } from "../../model/workerPresence";
import type { WorkerRecord, SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import type { Theme } from "../../state/useAppearance";
import type { ConnectionStatus } from "../../state/useHub";
import { FilterPopover, LeftIsland, RightIsland } from "../CanvasIslands";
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
  { id: "workers", label: "By Worker" },
];

export interface WorkspaceChromeProps {
  readonly connection: ConnectionStatus;
  readonly workers: readonly WorkerRecord[];
  readonly promptsTriggerRef?: RefObject<HTMLButtonElement | null>;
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
  promptsTriggerRef,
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
  const promptsOpen = useWorkspaceStore((s) => s.surface?.kind === "prompts");
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const isolated = useWorkspaceStore((s) => s.isolated);
  const openWorkers = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const onToggleWorkers = () => openWorkers();
  const onTogglePrompts = () => promptsOpen ? closeSurface() : openOverlay("prompts");
  const workerSlotsActive = projection === "workers";
  const online = workers.filter(isWorkerOnline);
  const onlineWorkerCount = online.length;
  const totalWorkerCount = workers.length;
  const pendingWorkerCount = workers.filter((w) => !w.revoked && w.approval === "pending").length;
  const reported = online.filter((w) => w.inventory != null);
  const occupiedSlotCount = reported.length
    ? reported.reduce((sum, w) => sum + Math.min(w.activeTasks, w.inventory!.slots), 0)
    : "—";
  const totalSlotCount = reported.length ? reported.reduce((sum, w) => sum + w.inventory!.slots, 0) : "—";
  const workerTotalLabel = `${onlineWorkerCount}/${totalWorkerCount}`;
  const slotLabel = `${occupiedSlotCount}/${totalSlotCount} slots occupied`;
  const pendingLabel = pendingWorkerCount > 0 ? ` · ${pendingWorkerCount} pending approval` : "";
  const workerTooltip = `${CONNECTION_LABELS[connection]} · ${onlineWorkerCount}/${totalWorkerCount} Workers online · ${slotLabel}${pendingLabel}`;
  const nonHealthy = connection !== "connected";

  /* Roving tabindex: the selected tab is the only stop; Arrow keys move
     selection and focus together, Home/End jump to either end. */
  const projectionRefs = useRef(new Map<WorkspaceProjection, HTMLButtonElement>());
  const onProjectionKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.nativeEvent.isComposing) return;
    const keys = ["ArrowRight", "ArrowLeft", "Home", "End"];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    const currentIndex = PROJECTIONS.findIndex((entry) => entry.id === projection);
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
            {spacesError ? (
              <span className="workspace-catalog-error" role="status" title={spacesError}>
                Space catalog unavailable; showing Task Spaces.
              </span>
            ) : null}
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
            aria-label={`Workers ${workerTotalLabel} · ${slotLabel}`}
            aria-haspopup="dialog"
            onClick={onToggleWorkers}
          >
            <span className="connection-dot" data-state={onlineWorkerCount ? "online" : "offline"} />
            <span>Workers</span> {workerTotalLabel}{" "}
            <span className="fleet-occupancy">
              · {occupiedSlotCount}/{totalSlotCount}
            </span>
          </button>
          {workerSlotsActive ? (
            <span className="workspace-filter-slot workspace-filter-trigger workspace-bar-action" aria-hidden="true">
              <SlidersHorizontal size={14} />
              <span>Filter</span>
              {(statuses.size > 0 || perspective === "active") && (
                <span className="workspace-filter-count">{statuses.size + Number(perspective === "active")}</span>
              )}
            </span>
          ) : (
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

          {nonHealthy ? (
            <span
              className="workspace-health"
              data-state={connection}
              role="status"
              title={`${CONNECTION_LABELS[connection]} — Worker and Snapshot facts may be last known.`}
            >
              {CONNECTION_LABELS[connection]}
            </span>
          ) : null}

          <button
            ref={promptsTriggerRef}
            type="button"
            className="workspace-bar-action"
            data-open={promptsOpen}
            aria-haspopup="dialog"
            aria-expanded={promptsOpen}
            aria-label="Prompts"
            title="Prompts"
            onClick={onTogglePrompts}
          >
            <BookText size={14} strokeWidth={1.75} aria-hidden="true" />
            <span className="workspace-bar-action-label">Prompts</span>
          </button>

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
              <Kbd decorative>⌘K</Kbd>
            </button>
          </div>

          <RightIsland
            theme={theme}
            onChangeTheme={onChangeTheme}
            onDisconnect={onDisconnect}
            disconnectPending={disconnectPending}
            onOpenShortcuts={() => openOverlay("shortcuts")}
            onOpenWorkers={onToggleWorkers}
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
    </header>
  );
}
