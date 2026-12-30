import { lazy, Suspense, useEffect, useMemo, useState, type RefObject } from "react";
import { BookText, CalendarClock, Check, ChevronDown, FolderKanban, Layers, Monitor, KeyRound, Shield, SlidersHorizontal, Webhook } from "lucide-react";
import { describeHubError } from "../../api/errors";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { useWorkspaceStore, type SurfaceKind } from "../../state/useWorkspaceStore";
import { Button } from "../../shared/ui/Button";
import { DropdownMenu, MenuCheckbox } from "../../shared/ui/DropdownMenu";
import { SettingsDialog, SettingsWorkbenchHost, type SettingsNavItem } from "../../shared/ui/SettingsDialog";
import { BrowserPreferences } from "./BrowserPreferences";
import type { Theme } from "../../state/useAppearance";
import { isSettingsSection } from "./useWorkspaceUrl";
import { ShortcutsModal } from "../ShortcutsModal";

const loadWebhooksPanel = () => import("../WebhooksPanel");
const loadAdminAccessPanel = () => import("../AdminAccessPanel");
const loadCapabilitiesPanel = () => import("../CapabilitiesPanel");
const loadSpacesPanel = () => import("../SpacesPanel");
const loadPromptsModal = () => import("../prompts/PromptsModal");
const loadRolesModal = () => import("../roles/RolesModal");
const loadSchedulesModal = () => import("../schedules/SchedulesModal");

const WebhooksPanel = lazy(() => loadWebhooksPanel().then((m) => ({ default: m.WebhooksPanel })));
const AdminAccessPanel = lazy(() => loadAdminAccessPanel().then((m) => ({ default: m.AdminAccessPanel })));
const CapabilitiesPanel = lazy(() => loadCapabilitiesPanel().then((m) => ({ default: m.CapabilitiesPanel })));
const SpacesPanel = lazy(() => loadSpacesPanel().then((m) => ({ default: m.SpacesPanel })));
const PromptsModal = lazy(() => loadPromptsModal().then((m) => ({ default: m.PromptsModal })));
const RolesModal = lazy(() => loadRolesModal().then((m) => ({ default: m.RolesModal })));
const SchedulesModal = lazy(() => loadSchedulesModal().then((m) => ({ default: m.SchedulesModal })));

function preloadSettingsPanels() {
  void loadSpacesPanel();
  void loadRolesModal();
  void loadPromptsModal();
  void import("../ResultMarkdown");
  void loadSchedulesModal();
  void loadCapabilitiesPanel();
  void loadAdminAccessPanel();
  void loadWebhooksPanel();
}

const settingsPaneFallback = <div className="settings-workbench-pane" aria-busy="true" />;

export function WorkspaceAdminModals({
  surface,
  hub,
  spaces,
  canWrite,
  theme, onChangeTheme,
  settingsTriggerRef,
  onClose,
  onCopyText,
}: {
  readonly surface: SurfaceKind | undefined;
  readonly hub: WorkspaceHub;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly canWrite: boolean;
  readonly theme: Theme;
  readonly onChangeTheme: (theme: Theme) => void;
  readonly settingsTriggerRef: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const openWorkersWorkbench = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const canInspectAdmin = hub.adminAuthorization === "confirmed" && !!hub.clientRef.current;
  const overlay = useWorkspaceStore(s => s.surface);
  const targetKey = overlay && "targetKey" in overlay ? overlay.targetKey : undefined;
  const returnRole = overlay?.kind === "prompts" ? overlay.returnRole : undefined;
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [policyError, setPolicyError] = useState<string | null>(null);
  const approval = hub.settings?.requireWorkerApproval;
  const policyDisabled = !canWrite || savingPolicy || !!hub.settingsError;

  async function changePolicy(requireWorkerApproval: boolean) {
    if (policyDisabled) return;
    setSavingPolicy(true);
    setPolicyError(null);
    try {
      await hub.updateSecurityTrust({ requireWorkerApproval });
    } catch (error) {
      setPolicyError(describeHubError(error));
    } finally {
      setSavingPolicy(false);
    }
  }

  const isSettingsOpen = Boolean(surface && isSettingsSection(surface));
  useEffect(() => {
    if (isSettingsOpen) preloadSettingsPanels();
  }, [isSettingsOpen]);

  const navValue = useMemo(() => {
    if (!surface || !isSettingsSection(surface)) return null;
    const items: SettingsNavItem[] = [
      { id: "preferences", label: "Preferences", group: "This Browser", icon: <Monitor size={14} aria-hidden /> },
      { id: "spaces", label: "Spaces", group: "Spaces & Work", icon: <FolderKanban size={14} aria-hidden /> },
      { id: "roles", label: "Roles", group: "Spaces & Work", icon: <Shield size={14} aria-hidden /> },
      { id: "prompts", label: "Prompts", group: "Spaces & Work", icon: <BookText size={14} aria-hidden /> },
      { id: "schedules", label: "Schedules", group: "Spaces & Work", icon: <CalendarClock size={14} aria-hidden /> },
      { id: "workers", label: "Manage workers", group: "Spaces & Work", icon: <Layers size={14} aria-hidden />, external: true },
      { id: "capabilities", label: "Capabilities", group: "Hub Configuration", icon: <SlidersHorizontal size={14} aria-hidden /> },
      ...(canInspectAdmin
        ? [
            { id: "adminAccess", label: "Admin access", group: "Hub Configuration" as const, icon: <KeyRound size={14} aria-hidden /> },
            { id: "workerApproval", label: "Worker Approval Policy", group: "Hub Configuration" as const, icon: <Shield size={14} aria-hidden /> },
            { id: "webhooks", label: "Webhooks", group: "Hub Configuration" as const, icon: <Webhook size={14} aria-hidden /> },
          ]
        : []),
    ];
    return {
      activeId: surface,
      items,
      onSelect: (id: string) => {
        if (id === "workers") openWorkersWorkbench();
        else if (id === "roles" && returnRole) openOverlay("roles", { targetKey: returnRole });
        else if (isSettingsSection(id)) openOverlay(id);
      },
    };
  }, [surface, openWorkersWorkbench, returnRole, canInspectAdmin, openOverlay]);

  return (
    <>
      {navValue && (
        <SettingsWorkbenchHost nav={navValue} onClose={onClose} returnFocus={settingsTriggerRef}>
          <Suspense fallback={settingsPaneFallback}>
            {surface === "preferences" && (
          <BrowserPreferences theme={theme} onChangeTheme={onChangeTheme} client={hub.clientRef.current}
            onClose={onClose} returnFocus={settingsTriggerRef} onDisconnect={() => { onClose(); void hub.logout(); }}
            disconnectPending={hub.logoutPending} />
        )}

        {surface === "prompts" && (
          <PromptsModal
            promptKey={targetKey}
            refreshRevision={hub.refreshRevision}
            clientRef={hub.clientRef}
            spaces={spaces}
            workers={hub.workers}
            canManage={canWrite}
            returnFocusRef={settingsTriggerRef}
            onClose={onClose}
            onCopyText={onCopyText}
          />
        )}

        {surface === "roles" && (
          <RolesModal
            initialRole={targetKey}
            clientRef={hub.clientRef}
            returnFocusRef={settingsTriggerRef}
            onClose={onClose}
            onCopyText={onCopyText}
            onInspectPrompts={(promptKey, roleName) => openOverlay("prompts", { targetKey: promptKey, returnRole: roleName })}
          />
        )}

        {surface === "schedules" && (
          <SchedulesModal
            clientRef={hub.clientRef}
            returnFocusRef={settingsTriggerRef}
            onClose={onClose}
            onCopyText={onCopyText}
          />
        )}

        {surface === "capabilities" && (
          <CapabilitiesPanel
            open
            onClose={onClose}
            capabilities={hub.capabilities}
            canManage={canWrite}
            workers={hub.workers}
            onInspectWorkers={() => openWorkersWorkbench()}
            returnFocusRef={settingsTriggerRef}
          />
        )}

        {surface === "spaces" && (
          <SpacesPanel
            revision={hub.spaceRevision}
            open
            onClose={onClose}
            client={hub.clientRef.current}
            canManage={canWrite}
            taskCountsBySpace={new Map(spaces.map((s) => [s.id, s.taskCount]))}
            onInspectWorkers={(spaceId) => openWorkersWorkbench(undefined, spaceId)}
            onMutated={() => void hub.refreshSnapshot()}
            returnFocusRef={settingsTriggerRef}
          />
        )}

        {surface === "webhooks" && hub.adminAuthorization === "confirmed" && hub.clientRef.current && (
          <WebhooksPanel
            client={hub.clientRef.current}
            failSession={hub.failSession}
            canTest={canWrite}
            onClose={onClose}
            returnFocusRef={settingsTriggerRef}
          />
        )}

        {surface === "workerApproval" && (
          <SettingsDialog label="Worker Approval Policy" onClose={onClose} returnFocus={settingsTriggerRef}
            busy={savingPolicy} onRefresh={() => { setPolicyError(null); void hub.refresh(); }}
            error={policyError ?? hub.settingsError}
            description="Applies to new Worker pairings across this Hub. Pairing codes with immediate approval bypass this requirement.">
            <div className="settings-detail browser-preferences">
              {!canInspectAdmin || typeof approval !== "boolean" ? (
                <p role="status">Worker approval policy unavailable.</p>
              ) : (
                <>
                  <div className="preference-row">
                    <div className="preference-copy">
                      <strong>Default enrollment policy</strong>
                      <span className="preference-desc">
                        {approval
                          ? "New Workers stay pending until an Admin approves them in Manage workers."
                          : "New Workers join immediately with a valid enrollment code."}
                      </span>
                    </div>
                    <div className="preference-control">
                      <DropdownMenu label="Change Worker approval" align="start" trigger={
                        <Button disabled={policyDisabled}>
                          {approval ? "Admin approval required" : "Automatic approval"}
                          <ChevronDown size={14} aria-hidden />
                        </Button>
                      }>
                        <MenuCheckbox className="settings-menu-item" checked={approval} disabled={policyDisabled}
                          onCheckedChange={checked => void changePolicy(checked)}>
                          <Check size={14} aria-hidden className={approval ? undefined : "invisible"} />
                          Require Worker approval
                        </MenuCheckbox>
                      </DropdownMenu>
                      {savingPolicy && <span role="status">Saving policy…</span>}
                    </div>
                  </div>
                  <div className="policy-summary-grid" role="radiogroup" aria-label="Approval modes">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={approval}
                      disabled={policyDisabled}
                      className="policy-summary-item"
                      data-active={approval ? "true" : undefined}
                      onClick={() => { if (!approval) void changePolicy(true); }}
                    >
                      <span className="policy-summary-head">
                        <strong>Admin approval required</strong>
                        {approval && <span className="policy-active-dot" aria-hidden />}
                      </span>
                      <p>Paired Workers remain quarantined until explicitly approved by an Admin.</p>
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={!approval}
                      disabled={policyDisabled}
                      className="policy-summary-item"
                      data-active={!approval ? "true" : undefined}
                      onClick={() => { if (approval) void changePolicy(false); }}
                    >
                      <span className="policy-summary-head">
                        <strong>Automatic approval</strong>
                        {!approval && <span className="policy-active-dot" aria-hidden />}
                      </span>
                      <p>Any Worker presenting a valid enrollment code can claim Tasks right away.</p>
                    </button>
                  </div>
                </>
              )}
            </div>
          </SettingsDialog>
        )}

        {surface === "adminAccess" && hub.adminAuthorization === "confirmed" && (
          <AdminAccessPanel
            revision={hub.accessRevision}
            open
            onClose={onClose}
            client={hub.clientRef.current}
            canManage={canWrite}
            onCopyText={onCopyText}
            returnFocusRef={settingsTriggerRef}
          />
        )}
          </Suspense>
        </SettingsWorkbenchHost>
      )}

      <ShortcutsModal
        open={surface === "shortcuts"}
        onClose={onClose}
        returnFocusRef={settingsTriggerRef}
      />
    </>
  );
}
