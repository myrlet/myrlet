/** Workspace navigation chrome: one navigation row with brand, Space scope, projection switcher, filters, fleet, List, and Settings. */

import { Dialog } from "../../shared/ui/Dialog";
import { IconButton } from "../../shared/ui/Button";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { BookOpen, ChartColumn, Cpu, Inbox, MessageSquare, Search, Settings, X } from "lucide-react";
import { lazy, startTransition, Suspense, useMemo, useRef } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { WorkerRecord, SnapshotTaskSummary, TaskStatus } from "../../api/types";
import type { TaskPerspective } from "../../model/taskFilters";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import { isSettingsSection } from "./useWorkspaceUrl";
import type { ConnectionStatus } from "../../state/useHub";
import { FilterPopover, LeftIsland } from "../CanvasIslands";
import { useDispatchSelector } from "../../state/DispatchContext";
import { slotMix } from "../../model/dispatch";
import { formatCount } from "../../format";
import { Kbd } from "../Kbd";
import { SpacePicker } from "../SpacePicker";
import { RunningNowPill } from "./RunningNowPill";
import { TelemetryRibbon } from "./TelemetryRibbon";
import { ProjectionSwitch } from "./ProjectionSwitch";
import {
  FINDER_SHORTCUT,
  PROJECTIONS,
  fleetSummary,
  nextProjectionId,
  spaceScopeLabel,
} from "./chromeFacts";

const MetricsWorkbench = lazy(() => import("../metrics/MetricsWorkbench"));

export interface WorkspaceChromeProps {
  readonly client?: HubClient | null;
  readonly readOnly?: boolean;
  readonly connection: ConnectionStatus;
  readonly workers: readonly WorkerRecord[];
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
  readonly historyOpen?: boolean;
  readonly onSelectProjection: (projection: WorkspaceProjection) => void;
}

export function WorkspaceChrome({
  client,
  readOnly = false,
  connection,
  workers,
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
  onSelectProjection, historyOpen = false,
}: WorkspaceChromeProps) {
  const panel = useWorkspaceStore(s => s.surface?.kind);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const openOverlaySmooth = (kind: Parameters<typeof openOverlay>[0]) => startTransition(() => openOverlay(kind));
  const metricsTrigger = useRef<HTMLButtonElement>(null);
  const metricsButton = (
    <IconButton ref={metricsTrigger} label="Metrics" title={currentSpace ? "Metrics" : "Choose a Space for Metrics"}
      className="xl:w-auto xl:gap-1 xl:px-2" aria-haspopup={currentSpace ? "dialog" : "menu"}
      aria-expanded={currentSpace ? panel === "metrics" : undefined}
      onClick={currentSpace ? () => openOverlaySmooth("metrics") : undefined}>
      <ChartColumn size={16} strokeWidth={1.8} aria-hidden /><span className="hidden xl:inline text-xs font-medium">Metrics</span>
    </IconButton>
  );
  const listOpen = panel === "list";
  const documentsOpen = panel === "documents";
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);
  const projection = useWorkspaceStore((s) => s.layoutMode);
  const isolated = useWorkspaceStore((s) => s.isolated);
  const openWorkers = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const onToggleWorkers = () => openWorkers();
  const tasks = useDispatchSelector((s) => s.tasks);
  const mix = useMemo(() => slotMix(workers, tasks), [workers, tasks]);
  const fleet = useMemo(() => fleetSummary(workers, mix, connection), [workers, mix, connection]);
  const nonHealthy = connection !== "connected";
  const scope = spaceScopeLabel(currentSpace, spaces);

  /* Roving tabindex: the selected tab is the only stop; Arrow keys move
     selection and focus together, Home/End jump to either end. */
  const projectionRefs = useRef(new Map<WorkspaceProjection, HTMLButtonElement>());
  const onProjectionKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (!isPlainKey(event)) return;
    const focused = PROJECTIONS.find(entry => projectionRefs.current.get(entry.id) === event.target)?.id ?? null;
    const nextId = nextProjectionId(projection, focused, event.key);
    if (nextId === null) return;
    event.preventDefault();
    // Keyboard focus can already be on the next tab while the previous
    // view transition is still waiting for its first frame.
    onSelectProjection(nextId);
    projectionRefs.current.get(nextId)?.focus();
  };

  return (
    <header className="workspace-chrome" aria-label="Workspace navigation">
      <div className="workspace-bar">
        <div className="dock-scope">
        <div className="workspace-bar-left">
          <LeftIsland onReset={() => {
            closeSurface();
            onSelectProjection("topology");
            if (perspective !== "all") onSelectPerspective("all");
            if (statuses.size > 0) onClearStatuses();
            if (workerToken !== null) onClearWorker();
            if (isolated) onClearIsolation();
          }} />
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
          {readOnly && (
            <span className="hub-pill" title="Read-only mode · mutations disabled">
              Read-only
            </span>
          )}
        </div>
        {projection === "topology" && !documentsOpen && (
          <div className="workspace-quick" role="group" aria-label="Canvas filters">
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
            {workerToken !== null && (
              <span className="island-token">
                <Cpu size={11} strokeWidth={1.75} aria-hidden="true" />
                <span className="island-token-label">{workerToken}</span>
                <button
                  type="button"
                  className="island-token-clear"
                  aria-label={`Clear ${workerToken}`}
                  onClick={onClearWorker}
                >
                  <X size={10} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            )}
            {isolated && (
              <span className="island-token" data-tone="isolate">
                <span className="island-token-label">Lineage</span>
                <button
                  type="button"
                  className="island-token-clear"
                  aria-label="Clear lineage isolation"
                  onClick={onClearIsolation}
                >
                  <X size={10} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            )}
          </div>
        )}
        </div>
        <ProjectionSwitch
          projection={projection}
          suppressed={documentsOpen || historyOpen}
          projectionRefs={projectionRefs}
          onSelectProjection={onSelectProjection}
          onKeyDown={onProjectionKeyDown}
        />
        <div className="workspace-bar-right">
          <RunningNowPill tasks={scopedTasks} scope={scope} />
          <TelemetryRibbon
            mix={mix}
            tasks={scopedTasks}
            scope={scope}
            stale={nonHealthy}
            workerSummary={fleet.workerSummary}
            workerAriaSummary={fleet.workerAriaSummary}
            workerState={fleet.workerState}
            workerTooltip={fleet.workerTooltip}
            onManageWorkers={onToggleWorkers}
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
              onClick={() => listOpen ? closeSurface() : openOverlaySmooth("list")}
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
              aria-expanded={panel === "chat"} onClick={() => panel === "chat" ? closeSurface() : openOverlaySmooth("chat")}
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
              aria-expanded={documentsOpen} onClick={() => documentsOpen ? closeSurface() : openOverlaySmooth("documents")}
            >
              <BookOpen size={15} strokeWidth={1.8} aria-hidden />
            </IconButton>
          )}
          {inboxTriggerRef && (
            <IconButton ref={inboxTriggerRef} className="inbox-trigger"
              title={pendingCount ? `Inbox · ${pendingCount} pending` : hasUnread ? "Inbox · Unread messages" : "Inbox"} label="Inbox"
              aria-description={pendingCount ? `${pendingCount} pending decisions` : hasUnread ? "Unread messages" : undefined} aria-haspopup="dialog"
              data-unread={(!pendingCount && hasUnread) || undefined} data-pending={pendingCount || undefined} aria-expanded={panel === "inbox"} onClick={() => panel === "inbox" ? closeSurface() : openOverlaySmooth("inbox")}>
              <Inbox size={16} strokeWidth={1.8} aria-hidden />
              {!!pendingCount && <><span className="dock-inbox-label">Inbox</span><strong className="dock-badge">{formatCount(pendingCount)}</strong></>}
            </IconButton>
          )}
          {currentSpace ? metricsButton : (
            <SpacePicker spaces={spaces} currentSpace={currentSpace} totalTaskCount={totalTaskCount}
              metricsTrigger={metricsButton} onSelectSpace={space => {
                onSelectSpace(space);
                openOverlaySmooth("metrics");
              }} />
          )}
          {panel === "metrics" && currentSpace && (
            <Dialog workbench label="Metrics" className="bench metrics-bench" onClose={closeSurface}
              resolveFinalFocus={() => metricsTrigger.current}>
              <Suspense fallback={<div role="status" className="surface-loading">Loading metrics…</div>}>
                <MetricsWorkbench key={currentSpace} spaceId={currentSpace} client={client}
                  workers={workers} tasks={tasks} truncated={tasksTruncated} stale={nonHealthy} />
              </Suspense>
            </Dialog>
          )}
          <IconButton ref={settingsTriggerRef} className="workspace-settings-trigger" label="Settings" title="Settings"
            aria-haspopup="dialog" aria-expanded={isSettingsSection(panel ?? null)} onClick={() => openOverlaySmooth("preferences")}>
            <Settings size={15} strokeWidth={1.75} aria-hidden />
          </IconButton>
        </div>
      </div>
    </header>
  );
}
