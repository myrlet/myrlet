import { useEffect, useState, type ReactNode, type RefObject } from "react";
import {
  BookOpen, BookText, CalendarClock, ChevronRight, FolderKanban, KeyRound, Keyboard, Layers,
  MessageSquare, Monitor, Moon, Power, Settings, Shield, SlidersHorizontal, Sun, Webhook,
} from "lucide-react";

import type { HubClient } from "../../api/client";
import type { SecurityTrustSettings, UpdateSecurityTrustRequest } from "../../api/types";
import { IconButton } from "../../shared/ui/Button";
import { DropdownMenu, MenuCheckbox, MenuItem, MenuRadio, MenuRadioGroup } from "../../shared/ui/DropdownMenu";
import { THEMES, type Theme } from "../../state/useAppearance";

const THEME_ICONS: Readonly<Record<Theme, typeof Monitor>> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

function SettingsLink({ icon, label, onOpen, mobile }: {
  icon: ReactNode;
  label: string;
  onOpen: () => void;
  mobile?: boolean;
}) {
  return (
    <MenuItem className={mobile ? "settings-menu-item mobile-drawer-item" : "settings-menu-item"} onClick={() => onOpen()}>
      {icon}
      <span className="settings-menu-item-label">{label}</span>
      <ChevronRight size={13} aria-hidden />
    </MenuItem>
  );
}

function HubEnvironment({ client }: { client: HubClient }) {
  const [status, setStatus] = useState("Checking…");
  const [identity, setIdentity] = useState<{ version: string; revision?: string } | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    client.remoteMcpStatus(controller.signal).then(value => {
      if (!controller.signal.aborted) setStatus(value);
    }).catch(() => { if (!controller.signal.aborted) setStatus("Unknown"); });
    client.health(controller.signal).then(value => {
      if (!controller.signal.aborted && value.version) {
        setIdentity({ version: value.version, revision: value.revision });
      }
    }).catch(() => { if (!controller.signal.aborted) setIdentity(null); });
    return () => controller.abort();
  }, [client]);
  const build = identity && `Hub ${identity.version}${identity.revision ? ` · ${identity.revision.slice(0, 7)}` : ""}`;
  return (
    <div className="settings-environment" role="status">
      {build && (
        <div className="settings-environment-version" title={identity?.revision ? `Revision ${identity.revision}` : undefined}>
          {build}
        </div>
      )}
      <div>Remote MCP · {status}</div>
    </div>
  );
}

interface RightIslandProps {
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
        <SettingsLink mobile icon={<BookOpen size={14} aria-hidden />} label="Board & Memory" onOpen={onOpenDocuments} />
        <SettingsLink mobile icon={<MessageSquare size={14} aria-hidden />} label="Space Chat" onOpen={onOpenChat} />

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

        <SettingsLink icon={<Layers size={14} aria-hidden />} label="Manage workers" onOpen={onOpenWorkers} />
        <SettingsLink icon={<FolderKanban size={14} strokeWidth={1.75} aria-hidden />} label="Spaces" onOpen={onOpenSpaces} />
        <SettingsLink icon={<BookText size={14} aria-hidden />} label="Prompts" onOpen={onOpenPrompts} />
        <SettingsLink icon={<Shield size={14} aria-hidden />} label="Roles" onOpen={onOpenRoles} />
        <SettingsLink icon={<CalendarClock size={14} aria-hidden />} label="Schedules" onOpen={onOpenSchedules} />
        <SettingsLink icon={<SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden />} label="Capabilities" onOpen={onOpenCapabilities} />
        {onOpenAdminAccess && (
          <SettingsLink icon={<KeyRound size={14} strokeWidth={1.75} aria-hidden />} label="Admin access" onOpen={onOpenAdminAccess} />
        )}
        {props.onOpenWebhooks && (
          <SettingsLink icon={<Webhook size={14} aria-hidden />} label="Webhooks & deliveries" onOpen={props.onOpenWebhooks} />
        )}
        <div className="settings-divider" role="separator" />

        <MenuItem className="settings-menu-item" onClick={() => onOpenShortcuts()}>
          <Keyboard size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Keyboard shortcuts</span>
        </MenuItem>
        <MenuItem
          className="settings-menu-item settings-menu-item-danger"
          disabled={disconnectPending}
          onClick={() => onDisconnect()}
        >
          <Power size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="settings-menu-item-label">Disconnect</span>
        </MenuItem>
        {props.client?.remoteMcpStatus && <HubEnvironment client={props.client} />}
      </DropdownMenu>
    </div>
  );
}
