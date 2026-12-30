import { lazy, Suspense, useMemo, useState, type RefObject } from "react";
import { BookText, CalendarClock, Check, ChevronDown, FolderKanban, KeyRound, Shield, SlidersHorizontal, Webhook } from "lucide-react";
import { describeHubError } from "../../api/errors";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { useWorkspaceStore, type SurfaceKind } from "../../state/useWorkspaceStore";
import { Button } from "../../shared/ui/Button";
import { DropdownMenu, MenuCheckbox } from "../../shared/ui/DropdownMenu";
import { SettingsDialog, SettingsWorkbenchNavContext, type SettingsNavItem } from "../../shared/ui/SettingsDialog";
import { ShortcutsModal } from "../ShortcutsModal";

const WebhooksPanel = lazy(() => import("../WebhooksPanel").then((m) => ({ default: m.WebhooksPanel })));
const AdminAccessPanel = lazy(() => import("../AdminAccessPanel").then((m) => ({ default: m.AdminAccessPanel })));
const CapabilitiesPanel = lazy(() => import("../CapabilitiesPanel").then((m) => ({ default: m.CapabilitiesPanel })));
const SpacesPanel = lazy(() => import("../SpacesPanel").then((m) => ({ default: m.SpacesPanel })));
const PromptsModal = lazy(() => import("../prompts/PromptsModal").then((m) => ({ default: m.PromptsModal })));
const RolesModal = lazy(() => import("../roles/RolesModal").then((m) => ({ default: m.RolesModal })));
const SchedulesModal = lazy(() => import("../schedules/SchedulesModal").then((m) => ({ default: m.SchedulesModal })));

const loading = <div role="status" className="surface-loading">Loading…</div>;

type SettingsSurfaceKind = "spaces" | "prompts" | "roles" | "schedules" | "capabilities" | "adminAccess" | "webhooks";
const SETTINGS_SURFACES = new Set<string>(["spaces", "prompts", "roles", "schedules", "capabilities", "adminAccess", "webhooks"]);

export function WorkspaceAdminModals({
  surface,
  hub,
  spaces,
  canWrite,
  settingsTriggerRef,
  onClose,
  onCopyText,
}: {
  readonly surface: SurfaceKind | undefined;
  readonly hub: WorkspaceHub;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly canWrite: boolean;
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
  const policyOpen = surface === "adminAccess" && targetKey === "workerApproval";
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

  const navValue = useMemo(() => {
    if (!surface || !SETTINGS_SURFACES.has(surface)) return null;
    const items: SettingsNavItem[] = [
      { id: "spaces", label: "Spaces", group: "Spaces & Work", icon: <FolderKanban size={14} aria-hidden /> },
      { id: "roles", label: "Roles", group: "Spaces & Work", icon: <Shield size={14} aria-hidden /> },
      { id: "prompts", label: "Prompts", group: "Spaces & Work", icon: <BookText size={14} aria-hidden /> },
      { id: "schedules", label: "Schedules", group: "Spaces & Work", icon: <CalendarClock size={14} aria-hidden /> },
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
      activeId: policyOpen ? "workerApproval" : surface,
      items,
      onSelect: (id: string) => {
        if (id === "workerApproval") openOverlay("adminAccess", { targetKey: id });
        else if (id === "roles" && returnRole) openOverlay("roles", { targetKey: returnRole });
        else openOverlay(id as SettingsSurfaceKind);
      },
    };
  }, [surface, policyOpen, returnRole, canInspectAdmin, openOverlay]);

  return (
    <>
      <SettingsWorkbenchNavContext.Provider value={navValue}>
      <Suspense fallback={loading}>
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

        {policyOpen && (
          <SettingsDialog label="Worker Approval Policy" onClose={onClose} returnFocus={settingsTriggerRef}
            busy={savingPolicy} onRefresh={() => { setPolicyError(null); void hub.refresh(); }}
            error={policyError ?? hub.settingsError}
            description="Applies to new Worker pairings across this Hub. Pairing codes with immediate approval bypass this requirement.">
            <div className="settings-detail">
              {!canInspectAdmin || typeof approval !== "boolean" ? (
                <p role="status">Worker approval policy unavailable.</p>
              ) : (
                <div className="flex items-center gap-2">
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
              )}
            </div>
          </SettingsDialog>
        )}

        {surface === "adminAccess" && !policyOpen && hub.adminAuthorization === "confirmed" && (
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
      </SettingsWorkbenchNavContext.Provider>

      <ShortcutsModal
        open={surface === "shortcuts"}
        onClose={onClose}
        returnFocusRef={settingsTriggerRef}
      />
    </>
  );
}
