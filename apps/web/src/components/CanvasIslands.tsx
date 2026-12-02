/**
 * The three floating islands over the full-bleed canvas.
 *
 * Left: brand and the live-connection pill. Center: the Active/All perspective,
 * the inline query, and the active filter tokens. Right: the settings menu
 * (appearance, Security & Trust, capabilities, shortcuts, disconnect).
 *
 * Every value is a Hub fact; nothing here infers health, progress, or a verdict.
 */

import { useEffect, useRef, useState } from "react";
import {
  Cpu,
  Keyboard,
  Monitor,
  Moon,
  Power,
  Search,
  Settings,
  SlidersHorizontal,
  Sun,
  X,
} from "lucide-react";

import type { TaskStatus } from "../api/types";
import type { SecurityTrustSettings, UpdateSecurityTrustRequest } from "../api/types";
import { formatCount } from "../format";
import type { TaskPerspective } from "../model/taskFilters";
import { THEMES } from "../state/useAppearance";
import type { Theme } from "../state/useAppearance";
import type { ConnectionStatus } from "../state/useHub";
import { BrandMark } from "./BrandMark";
import { StatusMenu } from "./StatusMenu";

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
}

export function LeftIsland(props: LeftIslandProps) {
  const { baseUrl, connection, eventCursor, onRefresh } = props;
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

export interface RightIslandProps {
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
  const settingsRef = useRef<HTMLDivElement | null>(null);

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

  return (
    <div className="island island-right" role="region" aria-label="Workers and settings">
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
