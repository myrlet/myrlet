/**
 * Workspace chrome controls: the brand cluster, the Filter popover, and the
 * Settings menu.
 *
 * The Filter popover owns the All / Active & Blocked perspective, the status
 * multi-select, and the active Worker / lineage tokens. It is only mounted for
 * the Topology projection; By Worker has no status narrowing of its own.
 *
 * Every value is a Hub fact; nothing here infers health, progress, or a verdict.
 */

import { IconButton } from "../shared/ui/Button";
import { DropdownMenu, MenuCheckbox, MenuItem, MenuRadio, MenuRadioGroup } from "../shared/ui/DropdownMenu";
import type { HubClient } from "../api/client";
import { useEffect, useState, useRef, type RefObject } from "react";
import {
  BookOpen,
  BookText,
  CalendarClock,
  Cpu,
  ChevronRight,
  FolderKanban,
  Layers,
  KeyRound,
  Webhook,
  Keyboard,
  MessageSquare,
  Monitor,
  Moon,
  Power,
  Settings,
  Shield,
  SlidersHorizontal,
  Sun,
  X,
} from "lucide-react";

import type { SecurityTrustSettings, TaskStatus, UpdateSecurityTrustRequest } from "../api/types";
import { formatCount } from "../format";
import type { TaskPerspective } from "../model/taskFilters";
import { THEMES } from "../state/useAppearance";
import type { Theme } from "../state/useAppearance";
import { Popover } from "../shared/ui/Popover";
import { BrandMark } from "./BrandMark";
import { StatusMenu } from "./StatusMenu";

const THEME_ICONS: Readonly<Record<Theme, typeof Monitor>> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

export function LeftIsland({ onReset }: { readonly onReset?: () => void } = {}) {
  if (onReset) {
    return (
      <button
        type="button"
        className="app-bar-brand workspace-brand border-0 bg-transparent p-0 cursor-pointer"
        onClick={onReset}
        title="Return to Topology & clear filters"
      >
        <BrandMark size={20} />
        <span className="brand-name">Myrlet</span>
      </button>
    );
  }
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
  /* A non-default filter is either an explicit perspective or one selected
     status. The trigger states how many are applied, never the raw total. */
  const nonDefaultCount =
    statuses.size + Number(perspective === "active") + Number(workerToken !== null) + Number(isolated);
  const filterLabel =
    nonDefaultCount === 0
      ? "Filter Tasks"
      : `Filter, ${nonDefaultCount} non-default filter${nonDefaultCount === 1 ? "" : "s"}`;

  const allButton = useRef<HTMLButtonElement>(null);
  const clearAll = (): void => {
    allButton.current?.focus({ preventScroll: true });
    if (perspective !== "all") onSelectPerspective("all");
    onClearStatuses();
    if (workerToken !== null) onClearWorker();
    if (isolated) onClearIsolation();
  };

  return (
    <div className="workspace-filter">
      <Popover
        label="Filters"
        className="workspace-filter-popover"
        trigger={
          <button
            type="button"
            className="workspace-filter-trigger workspace-bar-action"
            data-active={nonDefaultCount > 0 || undefined}
            aria-label={filterLabel}
            title={filterLabel}
          >
            <SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
            <span>Filter</span>
            {nonDefaultCount > 0 ? (
              <span className="workspace-filter-count tabular" aria-hidden="true">
                {nonDefaultCount}
              </span>
            ) : null}
          </button>
        }
      >
        <section className="workspace-filter-section">
          <div className="perspective-switch" role="group" aria-label="Focus perspective">
            <button
              type="button"
              className="perspective-btn"
              ref={allButton}
              data-active={perspective === "all" || perspective === "recent"}
              aria-pressed={perspective === "all" || perspective === "recent"}
              onClick={() => onSelectPerspective("all")}
              title={
                archivedCount > 0
                  ? `All canvas tasks · ${formatCount(archivedCount)} archived in History and List`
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
              title="Claimed (Starting, Running, Idle, Closing), Held, and Queued Tasks"
            >
              <span>Active &amp; Blocked</span>
              <span className="tabular">{formatCount(activeCount)}</span>
            </button>
          </div>
        </section>

        <section className="workspace-filter-section">
          <div className="workspace-filter-label">
            <span>Status</span>
            {nonDefaultCount > 0 && (
              <button type="button" className="workspace-filter-clear" onClick={clearAll}>Clear filters</button>
            )}
          </div>
          <StatusMenu statuses={statuses} counts={statusCounts} onToggle={onToggleStatus} />
        </section>

        {workerToken === null && !isolated ? null : (
          <div className="island-tokens workspace-filter-tokens">
            {workerToken === null ? null : (
              <span className="island-token">
                <Cpu size={11} strokeWidth={1.75} aria-hidden="true" />
                <span className="island-token-label">{workerToken}</span>
                <button
                  type="button"
                  className="island-token-clear"
                  aria-label={`Clear ${workerToken}`}
                  onClick={() => {
                    allButton.current?.focus({ preventScroll: true });
                    onClearWorker();
                  }}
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
                  onClick={() => {
                    allButton.current?.focus({ preventScroll: true });
                    onClearIsolation();
                  }}
                >
                  <X size={10} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            ) : null}
          </div>
        )}

      </Popover>
    </div>
  );
}

function HubEnvironment({ client }: { client: HubClient }) {
  const [status, setStatus] = useState("Checking…");
  useEffect(() => {
    const controller = new AbortController();
    client.remoteMcpStatus(controller.signal).then(value => {
      if (!controller.signal.aborted) setStatus(value);
    }).catch(() => { if (!controller.signal.aborted) setStatus("Unknown"); });
    return () => controller.abort();
  }, [client]);
  return <div className="settings-environment" role="status">Remote MCP · {status}</div>;
}

export interface RightIslandProps {
  readonly client?: HubClient | null;
  readonly onOpenWebhooks?: () => void;
  readonly canManageSecurity?: boolean;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly onDisconnect: () => void;
  /** A logout request is outstanding; the disconnect action stays disabled. */
  readonly disconnectPending?: boolean;
  readonly onOpenShortcuts: () => void;
  readonly onOpenWorkers: () => void;
  readonly onOpenSpaces: () => void;
  readonly onOpenPrompts: () => void;
  readonly onOpenRoles: () => void;
  readonly onOpenSchedules: () => void;
  readonly onOpenDocuments: () => void;
  readonly onOpenChat: () => void;
  readonly onOpenCapabilities: () => void;
  readonly onOpenAdminAccess?: () => void;
  readonly settings: SecurityTrustSettings | null;
  readonly settingsBusy: boolean;
  readonly settingsError: string | null;
  readonly onChangeSecurityTrust: (request: UpdateSecurityTrustRequest) => Promise<void>;
  readonly settingsTriggerRef?: RefObject<HTMLButtonElement | null>;
}

export function RightIsland(props: RightIslandProps) {
  const {
    canManageSecurity = true,
    theme,
    onChangeTheme,
    onDisconnect,
    disconnectPending,
    onOpenShortcuts,
    onOpenWorkers,
    onOpenSpaces,
    onOpenPrompts,
    onOpenRoles,
    onOpenSchedules,
    onOpenDocuments,
    onOpenChat,
    onOpenCapabilities,
    onOpenAdminAccess,
    settings,
    settingsBusy,
    settingsError,
    onChangeSecurityTrust,
    settingsTriggerRef,
  } = props;
  return (
    <div className="settings-menu-wrap workspace-settings">
      <DropdownMenu
        label="Settings"
        className="settings-popover"
        finalFocus={interaction => interaction === "keyboard"}
        trigger={
          <IconButton
            ref={settingsTriggerRef}
            className="workspace-settings-trigger"
            label="Settings and theme"
            title="Settings and theme"
          >
            <Settings size={15} strokeWidth={1.75} aria-hidden="true" />
          </IconButton>
        }
      >
        <div className="settings-section-label mobile-drawer-item">Workspace</div>
        <MenuItem className="settings-menu-item mobile-drawer-item" onClick={onOpenDocuments}>
          <BookOpen size={14} aria-hidden />
          <span className="settings-menu-item-label">Board &amp; Memory</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>

        <MenuItem className="settings-menu-item mobile-drawer-item" onClick={onOpenChat}>
          <MessageSquare size={14} aria-hidden />
          <span className="settings-menu-item-label">Space Chat</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>

        <div className="settings-divider mobile-drawer-item" role="separator" />
        <div className="settings-section-label">Appearance</div>
        <MenuRadioGroup className="theme-segment" aria-label="Appearance" value={theme} onValueChange={onChangeTheme}>
          {THEMES.map((option) => {
            const Icon = THEME_ICONS[option.id];
            const active = theme === option.id;
            return (
              <MenuRadio
                key={option.id}
                value={option.id}
                closeOnClick={false}
                className="theme-segment-btn"
                data-active={active}
              >
                <Icon size={13} strokeWidth={1.75} aria-hidden="true" />
                <span>{option.label}</span>
              </MenuRadio>
            );
          })}
        </MenuRadioGroup>

        <div className="settings-divider" role="separator" />

        <div className="settings-section-label">Security &amp; trust</div>
        <div className="settings-trust" role="group" aria-label="Security and trust">
          <MenuCheckbox
            className="settings-menu-item"
            checked={settings?.requireWorkerApproval ?? false}
            disabled={!canManageSecurity || settings === null || settingsBusy}
            onClick={() => {
              if (!canManageSecurity || settings === null) return;
              void onChangeSecurityTrust({
                requireWorkerApproval: !settings.requireWorkerApproval,
              }).catch(() => undefined);
            }}
          >
            <span className="settings-menu-item-label">Require Worker approval</span>
            <span className="settings-switch" data-on={settings?.requireWorkerApproval ?? false} aria-hidden="true" />
          </MenuCheckbox>
          {settingsError ? (
            <p className="settings-hint settings-hint-error" role="alert">
              {settingsError}
            </p>
          ) : null}
        </div>

        <div className="settings-divider" role="separator" />

        <MenuItem
          className="settings-menu-item"
          onClick={() => {
            onOpenWorkers();
          }}
        >
          <Layers size={14} aria-hidden="true" />
          <span className="settings-menu-item-label">Manage workers</span>
          <ChevronRight size={13} aria-hidden="true" />
        </MenuItem>

        <MenuItem
          className="settings-menu-item"
          onClick={() => {
            onOpenSpaces();
          }}
        >
          <FolderKanban size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Spaces</span>
          <ChevronRight size={13} aria-hidden="true" />
        </MenuItem>

        <MenuItem className="settings-menu-item" onClick={onOpenPrompts}>
          <BookText size={14} aria-hidden />
          <span className="settings-menu-item-label">Prompts</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>

        <MenuItem className="settings-menu-item" onClick={onOpenRoles}>
          <Shield size={14} aria-hidden />
          <span className="settings-menu-item-label">Roles</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>

        <MenuItem className="settings-menu-item" onClick={onOpenSchedules}>
          <CalendarClock size={14} aria-hidden />
          <span className="settings-menu-item-label">Schedules</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>

        <MenuItem
          className="settings-menu-item"

          onClick={() => {
            onOpenCapabilities();
          }}
        >
          <SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Capabilities</span>
          <ChevronRight size={13} aria-hidden="true" />
        </MenuItem>

        {onOpenAdminAccess && (
          <MenuItem
            className="settings-menu-item"
            onClick={() => {
              onOpenAdminAccess();
            }}
          >
            <KeyRound size={14} strokeWidth={1.75} aria-hidden="true" />
            <span className="settings-menu-item-label">Admin access</span>
            <ChevronRight size={13} aria-hidden="true" />
          </MenuItem>
        )}

        {props.onOpenWebhooks && <MenuItem className="settings-menu-item" onClick={props.onOpenWebhooks}>
          <Webhook size={14} aria-hidden />
          <span className="settings-menu-item-label">Webhooks &amp; deliveries</span>
          <ChevronRight size={13} aria-hidden />
        </MenuItem>}
        <div className="settings-divider" role="separator" />

        <MenuItem
          className="settings-menu-item"

          onClick={() => {
            onOpenShortcuts();
          }}
        >
          <Keyboard size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Keyboard shortcuts</span>
        </MenuItem>
        <MenuItem
          className="settings-menu-item settings-menu-item-danger"

          disabled={disconnectPending}
          onClick={() => {
            onDisconnect();
          }}
        >
          <Power size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Disconnect</span>
        </MenuItem>
        {props.client?.remoteMcpStatus && <HubEnvironment client={props.client} />}
      </DropdownMenu>
    </div>
  );
}
