/** Workspace navigation chrome: one 48px row with brand, Space scope, projection switcher, filters, fleet, Prompts, List, and Settings. */

import { Kbd } from "../Kbd";
import { BookText, GitBranch, Layers, ListTree, SlidersHorizontal } from "lucide-react";
import type { RefObject } from "react";

import type { SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import type { WorkspaceMode, WorkspaceProjection } from "../../model/workspaceMode";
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

export interface WorkspaceChromeProps {
  readonly elementRef?: RefObject<HTMLElement | null>;
  readonly connection: ConnectionStatus;
  readonly workersOpen: boolean;
  readonly onToggleWorkers: () => void;
  readonly workersTriggerRef: RefObject<HTMLButtonElement | null>;
  readonly onlineWorkerCount?: number;
  readonly totalWorkerCount?: number;
  readonly occupiedSlotCount?: number;
  readonly totalSlotCount?: number;
  readonly pendingWorkerCount?: number;
  readonly promptsOpen?: boolean;
  readonly onTogglePrompts?: () => void;
  readonly promptsTriggerRef?: RefObject<HTMLButtonElement | null>;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  /** A logout request is outstanding; the sign-out action stays disabled. */
  readonly disconnectPending?: boolean;
  readonly onOpenShortcuts: () => void;
  readonly onOpenCapabilities: () => void;
  readonly onOpenAdminAccess: () => void;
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
  readonly isolated: boolean;
  readonly onClearIsolation: () => void;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly currentSpace: string | null;
  readonly matchingCount?: number;
  readonly tasksTruncated?: boolean;
  readonly totalTaskCount: number;
  readonly onSelectSpace: (space: string) => void;
  readonly spacesError: string | null;
  readonly mode: WorkspaceMode;
  readonly onSelectMode: (mode: WorkspaceMode) => void;
  readonly projection?: WorkspaceProjection;
  readonly onSelectProjection?: (projection: WorkspaceProjection) => void;
}

export function WorkspaceChrome({
  elementRef,
  connection,
  workersOpen,
  onToggleWorkers,
  workersTriggerRef,
  onlineWorkerCount = 0,
  totalWorkerCount = 0,
  occupiedSlotCount = 0,
  totalSlotCount = 0,
  pendingWorkerCount = 0,
  promptsOpen = false,
  onTogglePrompts,
  promptsTriggerRef,
  theme,
  onChangeTheme,
  onDisconnect,
  disconnectPending,
  onOpenShortcuts,
  onOpenCapabilities,
  onOpenAdminAccess,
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
  isolated,
  onClearIsolation,
  spaces,
  currentSpace,
  totalTaskCount,
  matchingCount,
  tasksTruncated,
  onSelectSpace,
  spacesError,
  mode,
  onSelectMode,
  projection = "topology",
  onSelectProjection,
}: WorkspaceChromeProps) {
  const workerSlotsActive = projection === "workers";
  const handleWorkersPillClick = (): void => {
    if (onSelectProjection) {
      onSelectProjection("workers");
    } else {
      onToggleWorkers();
    }
  };

  const workerTotalLabel = `${onlineWorkerCount}/${totalWorkerCount}`;
  const slotLabel = `${occupiedSlotCount}/${totalSlotCount} slots occupied`;
  const pendingLabel =
    pendingWorkerCount > 0 ? ` · ${pendingWorkerCount} pending approval` : "";
  const workerTooltip = `${CONNECTION_LABELS[connection]} · ${onlineWorkerCount}/${totalWorkerCount} Workers online · ${slotLabel}${pendingLabel}`;
  const nonHealthy = connection !== "connected";

  return (
    <header ref={elementRef} className="workspace-chrome" aria-label="Workspace navigation">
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

          {onSelectProjection ? (
            <div
              className="projection-switch"
              role="tablist"
              aria-label="Workspace projection"
              data-active-projection={projection}
            >
              <span
                className="projection-switch-thumb"
                aria-hidden="true"
                data-projection={projection}
              />
              <button
                type="button"
                role="tab"
                aria-label="Topology"
                aria-selected={projection === "topology"}
                className="projection-switch-btn"
                title="Topology"
                data-active={projection === "topology"}
                onClick={() => onSelectProjection("topology")}
              >
                <GitBranch size={13} strokeWidth={1.75} aria-hidden="true" />
                <span>Topology</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-label="Worker Slots"
                aria-selected={projection === "workers"}
                className="projection-switch-btn"
                title="Worker Slots"
                data-active={projection === "workers"}
                onClick={() => onSelectProjection("workers")}
              >
                <Layers size={13} strokeWidth={1.75} aria-hidden="true" />
                <span>Worker Slots</span>
              </button>
            </div>
          ) : null}
        </div>

        <div className="workspace-bar-right">
          {workerSlotsActive ? (
            <span className="workspace-filter-slot workspace-filter-trigger workspace-bar-action" aria-hidden="true">
              <SlidersHorizontal size={14} /><span>Filter</span>
              {(statuses.size > 0 || perspective === "active") && <span className="workspace-filter-count">{statuses.size + Number(perspective === "active")}</span>}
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
            ref={workersTriggerRef}
            type="button"
            className="workspace-workers-trigger workspace-bar-action"
            data-open={workerSlotsActive || workersOpen}
            aria-pressed={workerSlotsActive}
            aria-label={`${workerTooltip}. Show Worker Slots.`}
            title={workerTooltip}
            onClick={handleWorkersPillClick}
          >
            <span
              className="connection-dot"
              data-state={connection === "connected" ? "online" : "offline"}
              aria-hidden="true"
            />
            <span className="workspace-workers-label">Workers</span>
            <span className="workers-trigger-count tabular" aria-hidden="true">
              {workerTotalLabel}
            </span>
            {pendingWorkerCount > 0 ? (
              <span className="workers-trigger-pending" aria-hidden="true">
                {pendingWorkerCount}
              </span>
            ) : null}
          </button>

          {onTogglePrompts ? (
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
          ) : null}

          <div className="mode-switch" role="group" aria-label="Task list panel">
            <button
              ref={listTriggerRef}
              type="button"
              className="mode-switch-btn mode-switch-list"
              data-active={mode === "list"}
              aria-pressed={mode === "list"}
              title={mode === "list" ? "Hide Task list panel (⌘K)" : "Show Task list panel (⌘K)"}
              onClick={() => onSelectMode(mode === "list" ? "board" : "list")}
            >
              <ListTree size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>List</span>
              <Kbd decorative>
                ⌘K
              </Kbd>
            </button>
          </div>

          <RightIsland
            theme={theme}
            onChangeTheme={onChangeTheme}
            onDisconnect={onDisconnect}
            disconnectPending={disconnectPending}
            onOpenShortcuts={onOpenShortcuts}
            onOpenCapabilities={onOpenCapabilities}
            onOpenAdminAccess={onOpenAdminAccess}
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
