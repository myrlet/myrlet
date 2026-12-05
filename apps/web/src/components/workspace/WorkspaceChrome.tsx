/** Workspace navigation chrome: brand/connection, scope filters, and settings. */

import { ListTree, Network, Server } from "lucide-react";
import type { RefObject } from "react";

import type { SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskWorkspaceSummary } from "../../model/taskWorkspaces";
import type { WorkspaceMode } from "../../model/workspaceMode";
import type { Theme } from "../../state/useAppearance";
import type { ConnectionStatus } from "../../state/useHub";
import { CenterIsland, LeftIsland, RightIsland } from "../CanvasIslands";
import { WorkspacePicker } from "../WorkspacePicker";

export interface WorkspaceChromeProps {
  readonly elementRef?: RefObject<HTMLElement | null>;
  readonly baseUrl: string;
  readonly connection: ConnectionStatus;
  readonly eventCursor: number;
  readonly onRefresh: () => void;
  readonly workersOpen: boolean;
  readonly onToggleWorkers: () => void;
  readonly workersTriggerRef: RefObject<HTMLButtonElement | null>;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  readonly onOpenShortcuts: () => void;
  readonly onOpenCapabilities: () => void;
  readonly settings: SecurityTrustSettings | null;
  readonly settingsBusy: boolean;
  readonly settingsError: string | null;
  readonly onChangeSecurityTrust: (request: UpdateSecurityTrustRequest) => Promise<void>;
  readonly perspective: TaskPerspective;
  readonly activeCount: number;
  readonly onSelectPerspective: (perspective: TaskPerspective) => void;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly statusCounts: Readonly<Record<TaskStatus, number>>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly onClearStatuses: () => void;
  readonly workerToken: string | null;
  readonly onClearWorker: () => void;
  readonly isolated: boolean;
  readonly onClearIsolation: () => void;
  readonly workspaces: readonly TaskWorkspaceSummary[];
  readonly currentWorkspace: string | null;
  readonly totalTaskCount: number;
  readonly onSelectWorkspace: (workspace: string) => void;
  readonly workspacesError: string | null;
  readonly mode: WorkspaceMode;
  readonly onSelectMode: (mode: WorkspaceMode) => void;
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
  theme,
  onChangeTheme,
  onDisconnect,
  onOpenShortcuts,
  onOpenCapabilities,
  settings,
  settingsBusy,
  settingsError,
  onChangeSecurityTrust,
  perspective,
  activeCount,
  onSelectPerspective,
  statuses,
  statusCounts,
  onToggleStatus,
  onClearStatuses,
  workerToken,
  onClearWorker,
  isolated,
  onClearIsolation,
  workspaces,
  currentWorkspace,
  totalTaskCount,
  onSelectWorkspace,
  workspacesError,
  mode,
  onSelectMode,
}: WorkspaceChromeProps) {
  return (
    <header ref={elementRef} className="workspace-chrome" aria-label="Workspace navigation">
      <div className="workspace-nav workspace-nav-primary">
        <LeftIsland
          baseUrl={baseUrl}
          connection={connection}
          eventCursor={eventCursor}
          onRefresh={onRefresh}
        />
        <nav className="workspace-primary-nav" aria-label="Primary workspace">
          <button
            type="button"
            className="workspace-nav-tab"
            data-active="true"
            aria-current="page"
          >
            <ListTree size={14} strokeWidth={1.75} aria-hidden="true" />
            <span>任务</span>
          </button>
        </nav>
        <button
          ref={workersTriggerRef}
          type="button"
          className="workspace-workers-trigger"
          data-open={workersOpen}
          aria-haspopup="dialog"
          aria-expanded={workersOpen}
          onClick={onToggleWorkers}
        >
          <Server size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>Workers</span>
        </button>
        <span className="header-spacer" />
        <RightIsland
          theme={theme}
          onChangeTheme={onChangeTheme}
          onDisconnect={onDisconnect}
          onOpenShortcuts={onOpenShortcuts}
          onOpenCapabilities={onOpenCapabilities}
          settings={settings}
          settingsBusy={settingsBusy}
          settingsError={settingsError}
          onChangeSecurityTrust={onChangeSecurityTrust}
        />
      </div>

      <div className="workspace-nav workspace-nav-secondary">
        <CenterIsland
          perspective={perspective}
          activeCount={activeCount}
          onSelectPerspective={onSelectPerspective}
          statuses={statuses}
          statusCounts={statusCounts}
          onToggleStatus={onToggleStatus}
          onClearStatuses={onClearStatuses}
          workerToken={workerToken}
          onClearWorker={onClearWorker}
          isolated={isolated}
          onClearIsolation={onClearIsolation}
        />
        <div className="workspace-filter-scope">
          <span className="workspace-context-kicker">筛选范围</span>
          <WorkspacePicker
            workspaces={workspaces}
            currentWorkspace={currentWorkspace}
            totalTaskCount={totalTaskCount}
            onSelectWorkspace={onSelectWorkspace}
          />
          {workspacesError ? (
            <span
              className="workspace-catalog-error"
              role="status"
              title={workspacesError}
            >
              Workspace catalog unavailable; showing Task Workspaces.
            </span>
          ) : null}
        </div>
        <div className="mode-switch" role="group" aria-label="Task view">
          <button
            type="button"
            className="mode-switch-btn"
            data-active={mode === "board"}
            aria-pressed={mode === "board"}
            onClick={() => onSelectMode("board")}
          >
            <Network size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Canvas</span>
          </button>
          <button
            type="button"
            className="mode-switch-btn"
            data-active={mode === "list"}
            aria-pressed={mode === "list"}
            onClick={() => onSelectMode("list")}
          >
            <ListTree size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>List</span>
          </button>
        </div>
      </div>
    </header>
  );
}
