/** Workspace navigation chrome: brand, Space funnel, projection switch, and settings. */

import { BookText, GitBranch, Layers, ListTree, Server } from "lucide-react";
import type { RefObject } from "react";

import type { SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import type { WorkspaceMode, WorkspaceProjection } from "../../model/workspaceMode";
import type { Theme } from "../../state/useAppearance";
import type { ConnectionStatus } from "../../state/useHub";
import { CenterIsland, LeftIsland, RightIsland } from "../CanvasIslands";
import { SpacePicker } from "../SpacePicker";

export interface WorkspaceChromeProps {
  readonly elementRef?: RefObject<HTMLElement | null>;
  readonly baseUrl: string;
  readonly connection: ConnectionStatus;
  readonly eventCursor: number;
  readonly onRefresh: () => void;
  readonly workersOpen: boolean;
  readonly onToggleWorkers: () => void;
  readonly workersTriggerRef: RefObject<HTMLButtonElement | null>;
  readonly onlineWorkerCount?: number;
  readonly totalWorkerCount?: number;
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
  baseUrl,
  connection,
  eventCursor,
  onRefresh,
  workersOpen,
  onToggleWorkers,
  workersTriggerRef,
  onlineWorkerCount,
  totalWorkerCount,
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
  onSelectSpace,
  spacesError,
  mode,
  onSelectMode,
  projection = "topology",
  onSelectProjection,
}: WorkspaceChromeProps) {
  const handleWorkersPillClick = (): void => {
    if (onSelectProjection) {
      onSelectProjection("workers");
    } else {
      onToggleWorkers();
    }
  };

  return (
    <header ref={elementRef} className="workspace-chrome" aria-label="Workspace navigation">
      <div className="workspace-nav workspace-nav-primary">
        <LeftIsland
          baseUrl={baseUrl}
          connection={connection}
          eventCursor={eventCursor}
          onRefresh={onRefresh}
        />
        <div className="workspace-filter-scope">
          <SpacePicker
            spaces={spaces}
            currentSpace={currentSpace}
            totalTaskCount={totalTaskCount}
            onSelectSpace={onSelectSpace}
          />
          {spacesError ? (
            <span
              className="workspace-catalog-error"
              role="status"
              title={spacesError}
            >
              Space catalog unavailable; showing Task Spaces.
            </span>
          ) : null}
        </div>
        <button
          ref={workersTriggerRef}
          type="button"
          className="workspace-workers-trigger"
          data-open={projection === "workers" || workersOpen}
          aria-pressed={projection === "workers"}
          aria-label={
            pendingWorkerCount > 0
              ? `Workers (${pendingWorkerCount} pending approval)`
              : undefined
          }
          title="Switch to Worker Slots projection"
          onClick={handleWorkersPillClick}
        >
          <Server size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>Workers</span>
          {totalWorkerCount !== undefined && totalWorkerCount > 0 ? (
            <span className="workers-trigger-count tabular" aria-hidden="true">
              {onlineWorkerCount ?? 0}/{totalWorkerCount}
            </span>
          ) : null}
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
            className="workspace-workers-trigger"
            data-open={promptsOpen}
            aria-haspopup="dialog"
            aria-expanded={promptsOpen}
            onClick={onTogglePrompts}
          >
            <BookText size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Prompts</span>
          </button>
        ) : null}
        <span className="header-spacer" />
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
        <div className="mode-switch" role="group" aria-label="Task list panel">
          <button
            ref={listTriggerRef}
            type="button"
            className="mode-switch-btn"
            data-active={mode === "list"}
            aria-pressed={mode === "list"}
            title={mode === "list" ? "Hide Task list panel (⌘K)" : "Show Task list panel (⌘K)"}
            onClick={() => onSelectMode(mode === "list" ? "board" : "list")}
          >
            <ListTree size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>List</span>
            <kbd className="kbd mono" aria-hidden="true">⌘K</kbd>
          </button>
        </div>
      </div>

      <div className="workspace-nav workspace-nav-secondary">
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
              aria-selected={projection === "topology"}
              className="projection-switch-btn"
              data-active={projection === "topology"}
              onClick={() => onSelectProjection("topology")}
            >
              <GitBranch size={13} strokeWidth={1.75} aria-hidden="true" />
              <span>Topology</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={projection === "workers"}
              className="projection-switch-btn"
              data-active={projection === "workers"}
              onClick={() => onSelectProjection("workers")}
            >
              <Layers size={13} strokeWidth={1.75} aria-hidden="true" />
              <span>Worker Slots</span>
            </button>
          </div>
        ) : null}
        <CenterIsland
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
        <span className="header-spacer" />
      </div>
    </header>
  );
}
