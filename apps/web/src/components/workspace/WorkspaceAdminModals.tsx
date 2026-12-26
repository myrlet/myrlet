import { lazy, Suspense, useMemo, type RefObject } from "react";
import { BookText, CalendarClock, FolderKanban, KeyRound, Shield, SlidersHorizontal, Webhook } from "lucide-react";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { useWorkspaceStore, type SurfaceKind } from "../../state/useWorkspaceStore";
import { SettingsWorkbenchNavContext, type SettingsNavItem } from "../../shared/ui/SettingsDialog";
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
  const navValue = useMemo(() => {
    if (!surface || !SETTINGS_SURFACES.has(surface)) return null;
    const items: SettingsNavItem[] = [
      { id: "spaces", label: "Spaces", group: "Workspace", icon: <FolderKanban size={14} aria-hidden /> },
      { id: "prompts", label: "Prompts", group: "Workspace", icon: <BookText size={14} aria-hidden /> },
      { id: "roles", label: "Roles", group: "Workspace", icon: <Shield size={14} aria-hidden /> },
      { id: "schedules", label: "Schedules", group: "Workspace", icon: <CalendarClock size={14} aria-hidden /> },
      { id: "capabilities", label: "Capabilities", group: "Workspace", icon: <SlidersHorizontal size={14} aria-hidden /> },
      ...(canInspectAdmin
        ? [
            { id: "adminAccess", label: "Admin access", group: "Security" as const, icon: <KeyRound size={14} aria-hidden /> },
            { id: "webhooks", label: "Webhooks", group: "Security" as const, icon: <Webhook size={14} aria-hidden /> },
          ]
        : []),
    ];
    return {
      activeId: surface,
      items,
      onSelect: (id: string) => openOverlay(id as SettingsSurfaceKind),
    };
  }, [surface, canInspectAdmin, openOverlay]);

  return (
    <>
      <SettingsWorkbenchNavContext.Provider value={navValue}>
      <Suspense fallback={loading}>
        {surface === "prompts" && (
          <PromptsModal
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
            clientRef={hub.clientRef}
            returnFocusRef={settingsTriggerRef}
            onClose={onClose}
            onCopyText={onCopyText}
            onInspectPrompts={() => openOverlay("prompts")}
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
      </SettingsWorkbenchNavContext.Provider>

      <ShortcutsModal
        open={surface === "shortcuts"}
        onClose={onClose}
        returnFocusRef={settingsTriggerRef}
      />
    </>
  );
}
