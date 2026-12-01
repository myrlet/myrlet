/**
 * The three floating islands over the full-bleed canvas.
 *
 * Left: brand, live-connection pill, mode switch, and the category scope.
 * Center: the Active/All perspective, the inline query, and the active filter
 * tokens. Right: the mini slot strip, which expands a quick fleet popover on
 * hover and opens the full Workers overlay on click, plus the settings menu.
 *
 * Every value is a Hub fact; nothing here infers health, progress, or a verdict.
 */

import { useEffect, useRef, useState } from "react";
import type { Ref } from "react";
import {
  Cpu,
  Keyboard,
  ListTree,
  Monitor,
  Moon,
  Network,
  Power,
  Search,
  Settings,
  SlidersHorizontal,
  Sun,
  X,
} from "lucide-react";

import type { TaskStatus, WorkerRecord } from "../api/types";
import type { SecurityTrustSettings, UpdateSecurityTrustRequest } from "../api/types";
import { formatCount, formatRelativeTime } from "../format";
import { workerExecutorKinds, workerSlots } from "../model/workerInventory";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import type { TaskCategorySummary } from "../model/taskCategories";
import type { TaskPerspective } from "../model/taskFilters";
import { THEMES } from "../state/useAppearance";
import type { Theme } from "../state/useAppearance";
import type { ConnectionStatus } from "../state/useHub";
import { BrandMark } from "./BrandMark";
import { CategoryPicker } from "./CategoryPicker";
import { StatusMenu } from "./StatusMenu";

export type WorkspaceMode = "board" | "list";

const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "Hub live",
  connecting: "Connecting…",
  reconnecting: "Reconnecting…",
  disconnected: "Disconnected",
};

const THEME_ICONS: Readonly<Record<Theme, typeof Monitor>> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

function originLabel(baseUrl: string): string {
  const trimmed = baseUrl.trim();
  if (trimmed === "") return "Same origin";
  try {
    return new URL(trimmed).host;
  } catch {
    return trimmed;
  }
}

export interface LeftIslandProps {
  readonly baseUrl: string;
  readonly connection: ConnectionStatus;
  readonly eventCursor: number;
  readonly onRefresh: () => void;
  /** Global navigation row: brand + Hub connection only. */
  readonly globalOnly?: boolean;
  readonly mode: WorkspaceMode;
  readonly onSelectMode: (mode: WorkspaceMode) => void;
  readonly categories: readonly TaskCategorySummary[];
  readonly currentCategory: string | null;
  readonly allTasksCount: number;
  readonly onSelectCategory: (category: string) => void;
}

export function LeftIsland(props: LeftIslandProps) {
  const {
    baseUrl,
    connection,
    eventCursor,
    onRefresh,
    globalOnly = false,
    mode,
    onSelectMode,
    categories,
    currentCategory,
    allTasksCount,
    onSelectCategory,
  } = props;
  const hostLabel = originLabel(baseUrl);
  const dot = connection === "connected" ? "online" : "offline";

  return (
    <div className="island island-left" role="region" aria-label="Workspace">
      <span className="app-bar-brand">
        <BrandMark size={20} />
        <span className="brand-name">Myrlet</span>
      </span>
      <button
        type="button"
        className="connection-pill"
        data-state={connection}
        title={`${hostLabel} · SSE cursor #${eventCursor} — click to refresh`}
        aria-label={`${CONNECTION_LABELS[connection]} — ${hostLabel}. Refresh the Snapshot.`}
        onClick={onRefresh}
      >
        <span className="connection-dot" data-state={dot} aria-hidden="true" />
        <span className="connection-text">{CONNECTION_LABELS[connection]}</span>
      </button>
      {globalOnly ? null : (
        <>
          <span className="island-divider" aria-hidden="true" />
          <div className="mode-switch" role="group" aria-label="Workspace mode">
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
          <span className="island-divider" aria-hidden="true" />
          <CategoryPicker
            categories={categories}
            currentCategory={currentCategory}
            totalTaskCount={allTasksCount}
            onSelectCategory={onSelectCategory}
          />
        </>
      )}
    </div>
  );
}

export interface CenterIslandProps {
  readonly perspective: TaskPerspective;
  readonly activeCount: number;
  readonly onSelectPerspective: (perspective: TaskPerspective) => void;
  readonly query: string;
  readonly onChangeQuery: (query: string) => void;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly statusCounts: Readonly<Record<TaskStatus, number>>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly onClearStatuses: () => void;
  readonly workerToken: string | null;
  readonly onClearWorker: () => void;
  readonly isolated: boolean;
  readonly onClearIsolation: () => void;
  readonly onOpenPalette: () => void;
}

export function CenterIsland(props: CenterIslandProps) {
  const {
    perspective,
    activeCount,
    onSelectPerspective,
    query,
    onChangeQuery,
    statuses,
    statusCounts,
    onToggleStatus,
    onClearStatuses,
    workerToken,
    onClearWorker,
    isolated,
    onClearIsolation,
    onOpenPalette,
  } = props;
  const searchRef = useRef<HTMLInputElement | null>(null);

  return (
    <div className="island island-center" role="region" aria-label="Filters">
      <div className="perspective-switch" role="group" aria-label="Task perspective">
        <button
          type="button"
          className="perspective-btn"
          data-active={perspective === "active"}
          aria-pressed={perspective === "active"}
          onClick={() => onSelectPerspective("active")}
          title="Held, Queued, and Dispatched Tasks"
        >
          <span>Active</span>
          <span className="tabular">{formatCount(activeCount)}</span>
        </button>
        <button
          type="button"
          className="perspective-btn"
          data-active={perspective === "all"}
          aria-pressed={perspective === "all"}
          onClick={() => onSelectPerspective("all")}
          title="Every loaded Task"
        >
          <span>All</span>
        </button>
      </div>

      <label className="filter-search">
        <Search size={13} strokeWidth={1.75} aria-hidden="true" />
        <input
          ref={searchRef}
          type="text"
          className="filter-search-input"
          placeholder="Search or jump…"
          aria-label="Search tasks"
          value={query}
          onChange={(event) => onChangeQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && query !== "") {
              event.preventDefault();
              event.stopPropagation();
              onChangeQuery("");
            }
          }}
        />
        {query === "" ? (
          <button
            type="button"
            className="filter-search-kbd"
            aria-label="Open the Command Palette"
            title="Open the Command Palette (⌘K)"
            onClick={onOpenPalette}
          >
            ⌘K
          </button>
        ) : (
          <button
            type="button"
            className="filter-search-clear"
            aria-label="Clear search"
            onClick={() => onChangeQuery("")}
          >
            <X size={11} strokeWidth={1.75} aria-hidden="true" />
          </button>
        )}
      </label>

      <StatusMenu
        statuses={statuses}
        counts={statusCounts}
        onToggle={onToggleStatus}
        onClear={onClearStatuses}
      />

      {statuses.size === 0 && workerToken === null && !isolated ? null : (
        <div className="island-tokens">
          {workerToken === null ? null : (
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
          {isolated ? (
            <span className="island-token" data-tone="isolate">
              <span className="island-token-label">Lineage isolated</span>
              <button
                type="button"
                className="island-token-clear"
                aria-label="Clear lineage isolation"
                onClick={onClearIsolation}
              >
                <X size={10} strokeWidth={1.75} aria-hidden="true" />
              </button>
            </span>
          ) : null}
        </div>
      )}
    </div>
  );
}

/** One compact slot square: filled when the Slot holds an active claim. */
function SlotSquares({ worker }: { readonly worker: WorkerRecord }) {
  const slots = workerSlots(worker);
  const active = Math.min(worker.activeTasks, slots);
  return (
    <span className="slot-strip" aria-hidden="true">
      {Array.from({ length: Math.min(slots, 6) }, (_, index) => (
        <span key={index} className="slot-strip-square" data-filled={index < active} />
      ))}
    </span>
  );
}

export interface RightIslandProps {
  readonly workers: readonly WorkerRecord[];
  readonly workersOpen: boolean;
  readonly onOpenWorkers: () => void;
  readonly workersTriggerRef?: Ref<HTMLButtonElement>;
  /** The global nav keeps fleet discovery in the Workers workspace. */
  readonly showFleet?: boolean;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  readonly onOpenShortcuts: () => void;
  readonly onOpenCapabilities: () => void;
  readonly settings: SecurityTrustSettings | null;
  readonly settingsBusy: boolean;
  readonly settingsError: string | null;
  readonly onChangeSecurityTrust: (request: UpdateSecurityTrustRequest) => Promise<void>;
}

export function RightIsland(props: RightIslandProps) {
  const {
    workers,
    workersOpen,
    onOpenWorkers,
    workersTriggerRef,
    showFleet = true,
    theme,
    onChangeTheme,
    onDisconnect,
    onOpenShortcuts,
    onOpenCapabilities,
    settings,
    settingsBusy,
    settingsError,
    onChangeSecurityTrust,
  } = props;
  const [menuOpen, setMenuOpen] = useState(false);
  const [fleetOpen, setFleetOpen] = useState(false);
  const settingsRef = useRef<HTMLDivElement | null>(null);
  const fleetHoverRef = useRef<number | null>(null);

  const online = workers.filter(isWorkerOnline);
  const totalSlots = workers.reduce((sum, worker) => sum + workerSlots(worker), 0);
  const activeSlots = workers.reduce((sum, worker) => sum + worker.activeTasks, 0);
  const freeSlots = Math.max(0, totalSlots - activeSlots);
  const onlineFree = online.reduce(
    (sum, worker) => sum + Math.max(0, workerSlots(worker) - worker.activeTasks),
    0,
  );

  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (target instanceof Node && settingsRef.current?.contains(target)) return;
      setMenuOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [menuOpen]);

  useEffect(() => () => {
    if (fleetHoverRef.current !== null) window.clearTimeout(fleetHoverRef.current);
  }, []);

  const scheduleFleet = (open: boolean): void => {
    if (fleetHoverRef.current !== null) window.clearTimeout(fleetHoverRef.current);
    fleetHoverRef.current = window.setTimeout(() => setFleetOpen(open), open ? 140 : 180);
  };

  const primaryOnline = online[0] ?? null;

  return (
    <div className="island island-right" role="region" aria-label="Workers and settings">
      {showFleet ? (
        <>
          <div
            className="fleet-trigger-wrap"
            onMouseEnter={() => scheduleFleet(true)}
            onMouseLeave={() => scheduleFleet(false)}
            onFocusCapture={() => setFleetOpen(true)}
            onBlurCapture={() => scheduleFleet(false)}
          >
            <button
              ref={workersTriggerRef}
              type="button"
              className="fleet-trigger"
              data-open={workersOpen}
              aria-expanded={workersOpen}
              aria-label={`Workers ${online.length}/${workers.length}, ${onlineFree} slots online free`}
              title={`Workers — ${online.length} of ${workers.length} online · ${onlineFree}/${totalSlots} slots online free`}
              onClick={onOpenWorkers}
            >
              <span
                className="connection-dot"
                data-state={online.length > 0 ? "online" : "offline"}
                aria-hidden="true"
              />
              {primaryOnline === null ? (
                <span className="fleet-trigger-name">No Worker online</span>
              ) : (
                <span className="fleet-trigger-name truncate">{workerLabel(primaryOnline)}</span>
              )}
              <SlotSquares worker={primaryOnline ?? workers[0] ?? { activeTasks: 0, inventory: null } as never} />
              <span className="fleet-trigger-count tabular">
                {online.length}/{workers.length}
              </span>
            </button>

            {fleetOpen && !workersOpen ? (
              <div className="fleet-popover" role="menu" aria-label="Quick fleet">
                <div className="fleet-popover-head">
                  <span>
                    {online.length} online · {freeSlots}/{totalSlots} free
                  </span>
                  <span className="tabular muted">{workers.length} registered</span>
                </div>
                <ul className="fleet-popover-list">
                  {workers.map((worker) => (
                    <FleetPopoverRow key={worker.workerId} worker={worker} />
                  ))}
                </ul>
                <button type="button" className="fleet-popover-manage" onClick={onOpenWorkers}>
                  Manage all workers →
                </button>
              </div>
            ) : null}
          </div>

          <span className="island-divider" aria-hidden="true" />
        </>
      ) : null}

      <div className="settings-menu-wrap" ref={settingsRef}>
        <button
          type="button"
          className="icon-button"
          aria-label="Settings and theme"
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          title="Settings and theme"
          onClick={() => setMenuOpen((current) => !current)}
        >
          <Settings size={15} strokeWidth={1.75} aria-hidden="true" />
        </button>

        {menuOpen ? (
          <div className="settings-popover" role="menu" aria-label="Settings">
            <div className="settings-section-label">APPEARANCE</div>
            <div className="theme-segment" role="group" aria-label="Appearance">
              {THEMES.map((option) => {
                const Icon = THEME_ICONS[option.id];
                const active = theme === option.id;
                return (
                  <button
                    key={option.id}
                    type="button"
                    className="theme-segment-btn"
                    role="menuitemradio"
                    aria-checked={active}
                    data-active={active}
                    onClick={() => onChangeTheme(option.id)}
                  >
                    <Icon size={13} strokeWidth={1.75} aria-hidden="true" />
                    <span>{option.label}</span>
                  </button>
                );
              })}
            </div>

            <div className="settings-divider" role="separator" />

            <div className="settings-section-label">SECURITY &amp; TRUST</div>
            <div className="settings-trust" role="group" aria-label="Security and trust">
              <button
                type="button"
                className="settings-menu-item"
                role="menuitemcheckbox"
                aria-checked={settings?.requireWorkerApproval ?? false}
                disabled={settings === null || settingsBusy}
                onClick={() => {
                  if (settings === null) return;
                  void onChangeSecurityTrust({
                    requireWorkerApproval: !settings.requireWorkerApproval,
                  }).catch(() => undefined);
                }}
              >
                <span className="settings-menu-item-label">Require Worker approval</span>
                <span
                  className="settings-switch"
                  data-on={settings?.requireWorkerApproval ?? false}
                  aria-hidden="true"
                />
              </button>
              {settingsError ? (
                <p className="settings-hint settings-hint-error" role="alert">
                  {settingsError}
                </p>
              ) : null}
            </div>

            <div className="settings-divider" role="separator" />

            <button
              type="button"
              className="settings-menu-item"
              role="menuitem"
              onClick={() => {
                setMenuOpen(false);
                onOpenCapabilities();
              }}
            >
              <SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
              <span className="settings-menu-item-label">Capabilities</span>
            </button>

            <div className="settings-divider" role="separator" />

            <button
              type="button"
              className="settings-menu-item"
              role="menuitem"
              onClick={() => {
                setMenuOpen(false);
                onOpenShortcuts();
              }}
            >
              <Keyboard size={14} strokeWidth={1.75} aria-hidden="true" />
              <span className="settings-menu-item-label">Keyboard shortcuts</span>
              <kbd className="kbd mono">?</kbd>
            </button>
            <button
              type="button"
              className="settings-menu-item settings-menu-item-danger"
              role="menuitem"
              onClick={() => {
                setMenuOpen(false);
                onDisconnect();
              }}
            >
              <Power size={14} strokeWidth={1.75} aria-hidden="true" />
              <span className="settings-menu-item-label">Disconnect</span>
            </button>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function FleetPopoverRow({ worker }: { readonly worker: WorkerRecord }) {
  const slots = workerSlots(worker);
  const relative = formatRelativeTime(worker.lastSeenAtMs);
  const executorKind = workerExecutorKinds(worker)[0] ?? "No executor";
  const lastSeenDate = worker.lastSeenAtMs == null ? null : new Date(worker.lastSeenAtMs);
  const lastSeenIso =
    lastSeenDate === null || Number.isNaN(lastSeenDate.getTime())
      ? null
      : lastSeenDate.toISOString();

  return (
    <li className="fleet-popover-row">
      <span
        className="connection-dot"
        data-state={isWorkerOnline(worker) ? "online" : "offline"}
        aria-hidden="true"
      />
      <span className="fleet-popover-name truncate">{workerLabel(worker)}</span>
      <span
        className="fleet-popover-meta mono tabular"
        title={`${executorKind} · ${worker.activeTasks}/${slots} slots · last contact ${
          lastSeenIso ?? "unknown"
        }`}
      >
        <span>
          {worker.activeTasks}/{slots}
        </span>
        <span aria-hidden="true">·</span>
        <time dateTime={lastSeenIso ?? undefined}>{relative}</time>
      </span>
    </li>
  );
}
