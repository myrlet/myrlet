/**
 * Workspace chrome controls: the brand cluster, the Filter popover, and the
 * Settings menu.
 *
 * The Filter popover owns the All / Active & Blocked perspective, the status
 * multi-select, and the active Worker / lineage tokens. It is only mounted for
 * the Topology projection; Worker Slots has no status narrowing of its own.
 *
 * Every value is a Hub fact; nothing here infers health, progress, or a verdict.
 */

import { Kbd } from "./Kbd";
import { useEffect, useId, useRef, useState } from "react";
import type { RefObject } from "react";
import {
  Cpu,
  ChevronRight,
  Layers,
  KeyRound,
  Keyboard,
  Monitor,
  Moon,
  Power,
  Settings,
  SlidersHorizontal,
  Sun,
  X,
} from "lucide-react";

import type { SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../api/types";
import { formatCount } from "../format";
import type { TaskPerspective } from "../model/taskFilters";
import { THEMES } from "../state/useAppearance";
import type { Theme } from "../state/useAppearance";
import { useEscapeLayer } from "../state/useEscapeLayer";
import { BrandMark } from "./BrandMark";
import { StatusMenu } from "./StatusMenu";

const THEME_ICONS: Readonly<Record<Theme, typeof Monitor>> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

export function LeftIsland() {
  return (
    <span className="app-bar-brand workspace-brand">
      <BrandMark size={20} />
      <span className="brand-name">Myrlet</span>
    </span>
  );
}

export interface FilterPopoverProps {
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
}

export function FilterPopover(props: FilterPopoverProps) {
  const {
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
  } = props;
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const popoverId = useId();

  /* A non-default filter is either an explicit perspective or one selected
     status. The trigger states how many are applied, never the raw total. */
  const nonDefaultCount = statuses.size + (perspective === "active" ? 1 : 0);
  const filterLabel =
    nonDefaultCount === 0
      ? "Filter Tasks"
      : `Filter, ${nonDefaultCount} non-default filter${nonDefaultCount === 1 ? "" : "s"}`;

  useEscapeLayer(open, () => {
    setOpen(false);
    triggerRef.current?.focus();
  });

  useEffect(() => {
    if (!open) return;
    const firstControl = popoverRef.current?.querySelector<HTMLElement>(
      "button:not([disabled])",
    );
    firstControl?.focus();
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (rootRef.current?.contains(target) || popoverRef.current?.contains(target)) {
        return;
      }
      /* The status menu is portaled to the body, but it belongs to this
         popover: choosing a status must not dismiss the whole filter surface. */
      if (target instanceof Element && target.closest(".filter-status-menu")) {
        return;
      }
      setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [open]);

  const clearAll = (): void => {
    if (perspective !== "all") onSelectPerspective("all");
    onClearStatuses();
  };

  return (
    <div className="workspace-filter" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="workspace-filter-trigger workspace-bar-action"
        data-active={nonDefaultCount > 0 ? "true" : undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? popoverId : undefined}
        aria-label={filterLabel}
        title={filterLabel}
        onClick={() => setOpen((current) => !current)}
      >
        <SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
        <span>Filter</span>
        {nonDefaultCount > 0 ? (
          <span className="workspace-filter-count tabular" aria-hidden="true">
            {nonDefaultCount}
          </span>
        ) : null}
      </button>

      {open ? (
        <div
          ref={popoverRef}
          id={popoverId}
          className="workspace-filter-popover"
          role="dialog"
          aria-label="Filters"
        >
          <section className="workspace-filter-section">
            <span className="workspace-filter-label">Perspective</span>
            <div className="perspective-switch" role="group" aria-label="Focus perspective">
              <button
                type="button"
                className="perspective-btn"
                data-active={perspective === "all" || perspective === "recent"}
                aria-pressed={perspective === "all" || perspective === "recent"}
                onClick={() => onSelectPerspective("all")}
                title={
                  archivedCount > 0
                    ? `Every loaded Task, including ${formatCount(archivedCount)} archived`
                    : "Every loaded Task"
                }
              >
                <span>All</span>
              </button>
              <button
                type="button"
                className="perspective-btn"
                data-active={perspective === "active"}
                aria-pressed={perspective === "active"}
                onClick={() => onSelectPerspective("active")}
                title="Dispatched, Held, and Queued Tasks"
              >
                <span>Active &amp; Blocked</span>
                <span className="tabular">{formatCount(activeCount)}</span>
              </button>
            </div>
          </section>

          <section className="workspace-filter-section">
            <span className="workspace-filter-label">Status</span>
            <StatusMenu
              statuses={statuses}
              counts={statusCounts}
              onToggle={onToggleStatus}
              onClear={onClearStatuses}
            />
          </section>

          {workerToken === null && !isolated && nonDefaultCount === 0 ? null : (
            <div className="island-tokens workspace-filter-tokens">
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

          {nonDefaultCount > 0 ? (
            <button type="button" className="workspace-filter-clear" onClick={clearAll}>
              Clear filters
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export interface RightIslandProps {
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  /** A logout request is outstanding; the disconnect action stays disabled. */
  readonly disconnectPending?: boolean;
  readonly onOpenShortcuts: () => void;
  readonly onOpenWorkers: () => void;
  readonly onOpenCapabilities: () => void;
  readonly onOpenAdminAccess: () => void;
  readonly settings: SecurityTrustSettings | null;
  readonly settingsBusy: boolean;
  readonly settingsError: string | null;
  readonly onChangeSecurityTrust: (request: UpdateSecurityTrustRequest) => Promise<void>;
  readonly settingsTriggerRef?: RefObject<HTMLButtonElement | null>;
}

export function RightIsland(props: RightIslandProps) {
  const {
    theme,
    onChangeTheme,
    onDisconnect,
    disconnectPending,
    onOpenShortcuts,
    onOpenWorkers,
    onOpenCapabilities,
    onOpenAdminAccess,
    settings,
    settingsBusy,
    settingsError,
    onChangeSecurityTrust,
    settingsTriggerRef,
  } = props;
  const [menuOpen, setMenuOpen] = useState(false);
  const settingsRef = useRef<HTMLDivElement | null>(null);
  const localTriggerRef = useRef<HTMLButtonElement | null>(null);
  const triggerRef = settingsTriggerRef ?? localTriggerRef;
  const popoverRef = useRef<HTMLDivElement | null>(null);

  useEscapeLayer(menuOpen, () => {
    setMenuOpen(false);
    triggerRef.current?.focus();
  });

  useEffect(() => {
    if (!menuOpen) return;
    const firstItem = popoverRef.current?.querySelector<HTMLElement>(
      'button:not([disabled]), [role="menuitem"]:not([disabled]), [role="menuitemradio"]:not([disabled]), [role="menuitemcheckbox"]:not([disabled])',
    );
    firstItem?.focus();
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (target instanceof Node && settingsRef.current?.contains(target)) return;
      setMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [menuOpen]);

  return (
    <div className="settings-menu-wrap workspace-settings" ref={settingsRef}>
      <button
        ref={triggerRef}
        type="button"
        className="icon-button workspace-settings-trigger"
        aria-label="Settings and theme"
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        title="Settings and theme"
        onClick={() => setMenuOpen((current) => !current)}
      >
        <Settings size={15} strokeWidth={1.75} aria-hidden="true" />
      </button>

      {menuOpen ? (
        <div
          ref={popoverRef}
          className="settings-popover"
          role="menu"
          aria-label="Settings"
          onKeyDown={(event) => {
            if (
              event.key !== "ArrowDown" &&
              event.key !== "ArrowUp" &&
              event.key !== "Home" &&
              event.key !== "End"
            ) {
              return;
            }
            const items = Array.from(
              popoverRef.current?.querySelectorAll<HTMLElement>(
                '[role^="menuitem"]:not([disabled])',
              ) ?? [],
            );
            if (items.length === 0) return;
            event.preventDefault();
            const current = items.indexOf(document.activeElement as HTMLElement);
            const next =
              event.key === "Home"
                ? 0
                : event.key === "End"
                  ? items.length - 1
                  : event.key === "ArrowDown"
                    ? (current + 1) % items.length
                    : (current - 1 + items.length) % items.length;
            items[next]?.focus();
          }}
        >
          <div className="settings-section-label">Appearance</div>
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

          <div className="settings-section-label">Security &amp; trust</div>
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

          <button type="button" className="settings-menu-item" role="menuitem" onClick={() => {
            setMenuOpen(false);
            onOpenWorkers();
          }}>
            <Layers size={14} aria-hidden="true" />
            <span className="settings-menu-item-label">Manage workers</span>
            <ChevronRight size={13} aria-hidden="true" />
          </button>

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
            <ChevronRight size={13} aria-hidden="true" />
          </button>

          <button
            type="button"
            className="settings-menu-item"
            role="menuitem"
            onClick={() => {
              setMenuOpen(false);
              onOpenAdminAccess();
            }}
          >
            <KeyRound size={14} strokeWidth={1.75} aria-hidden="true" />
            <span className="settings-menu-item-label">Admin access</span>
            <ChevronRight size={13} aria-hidden="true" />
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
            <Kbd>?</Kbd>
          </button>
          <button
            type="button"
            className="settings-menu-item settings-menu-item-danger"
            role="menuitem"
            disabled={disconnectPending}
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
  );
}
