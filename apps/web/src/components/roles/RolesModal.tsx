import { EmptyState } from "../../shared/ui/EmptyState";
import { useEffect, useRef, useState, type RefObject } from "react";
import { ArrowUpRight, Shield } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { RoleRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { MasterDetail } from "../../shared/ui/PanelLayout";
import { SettingsDialog, PropertyList, revealSettingsSelection } from "../../shared/ui/SettingsDialog";
import { CommandBlock } from "../CommandBlock";

const rolesSessionCache = new WeakMap<HubClient, RoleRecord[]>();

export function RolesModal({ initialRole, clientRef, returnFocusRef, onClose, onCopyText, onInspectPrompts }: {
  clientRef: RefObject<HubClient | null>;
  returnFocusRef?: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  onCopyText: (label: string, text: string) => void;
  initialRole?: string;
  onInspectPrompts?: (promptKey: string, roleName: string) => void;
}) {
  const [selection, selectRole] = useState<string>(initialRole ?? "");
  const closeRef = useRef<HTMLButtonElement>(null);
  const promptLink = useRef<HTMLButtonElement>(null);
  const [version, refresh] = useState(0);
  const client = clientRef.current;
  const [{ roles, loading, error }, setCatalog] = useState(() => {
    const cached = client ? rolesSessionCache.get(client) : undefined;
    return { roles: cached ?? ([] as RoleRecord[]), loading: !cached, error: "" };
  });
  useEffect(() => {
    if (!client) {
      setCatalog({ roles: [], loading: false, error: "Roles are unavailable without a Hub connection." });
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    setCatalog(previous => ({ ...previous, loading: previous.roles.length === 0, error: "" }));
    void client.listRoles(signal).then(({ roles }) => {
      if (!signal.aborted) {
        rolesSessionCache.set(client, roles);
        setCatalog({ roles, loading: false, error: "" });
      }
    }).catch(err => {
      if (signal.aborted) return;
      const error = err instanceof HubApiError && err.status === 404
        ? "Roles are unavailable on this Hub." : describeHubError(err, "Could not load Roles.");
      setCatalog({ roles: [], loading: false, error });
    });
    return () => controller.abort();
  }, [client, version]);
  const selectedRole = selection ? roles.find(role => role.name === selection) : roles[0];
  const promptKey = selectedRole?.promptKey;
  // Wait for both the catalog and the dialog's initial focus. Don't steal focus if the user moved on.
  useEffect(() => {
    if (!initialRole || selection !== initialRole || !promptKey) return;
    const frame = requestAnimationFrame(() => {
      if (document.activeElement === closeRef.current) promptLink.current?.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [initialRole, selection, promptKey]);
  const cliSnippet = selectedRole ? `myrlet submit --role ${selectedRole.name} --title "..." --prompt "..."` : "";

  return (
    <SettingsDialog wide label="Roles" icon={<Shield size={16} aria-hidden />}
      description="Read-only blueprints · Manage Roles with the CLI or Owner Agent."
      onClose={onClose} closeRef={closeRef} returnFocus={returnFocusRef} error={error} busy={loading} onRefresh={() => refresh(v => v + 1)}>
      <MasterDetail>
        <aside className="settings-rail" aria-label="Role list">
          {loading && roles.length === 0 ? (
            <EmptyState>Loading Roles…</EmptyState>
          ) : roles.length === 0 ? (
            !error && <EmptyState>No Role blueprints configured yet.</EmptyState>
          ) : (
            <ul className="settings-list" aria-label="Configured Roles">
              {roles.map((role) => {
                const active = role.name === selectedRole?.name;
                return (
                  <li key={role.name}>
                    <button
                      type="button"
                      ref={active ? revealSettingsSelection : undefined}
                      className="flex flex-col gap-1"
                      aria-pressed={active}
                      onClick={() => selectRole(role.name)}
                    >
                      <span className="flex items-baseline justify-between gap-2">
                        <span className="font-semibold mono">{role.name}</span>
                        {role.spaceId && <span className="text-muted text-xs truncate" title={role.spaceId}>{role.spaceId}</span>}
                      </span>
                      {role.promptKey && role.promptKey !== role.name &&
                        <span className="text-secondary text-xs">Prompt: <span className="mono">{role.promptKey}</span></span>}
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </aside>

        <section className="settings-detail">
          {selection && !selectedRole && !loading && !error && <p role="alert">Role “{selection}” no longer exists.</p>}
          {selectedRole && <>
            <header className="flex flex-col gap-1 border-b border-subtle pb-3">
              <h3 className="mono">{selectedRole.name}</h3>
              {selectedRole.description && <p className="text-secondary">{selectedRole.description}</p>}
            </header>
            <PropertyList items={[
              ["Default Space", selectedRole.spaceId ?? <span className="text-muted">Caller decides</span>],
              ["Linked Named Prompt", (
                promptKey && onInspectPrompts ? (
                  <button type="button" ref={promptLink} className="task-section-link mono flex-nowrap text-start"
                    onClick={() => onInspectPrompts(promptKey, selectedRole.name)}>
                    {promptKey} <ArrowUpRight size={12} className="shrink-0" aria-hidden />
                  </button>
                ) : promptKey ?? <span className="text-muted">None</span>
              )],
              ["Tags (with auto tag)", <span className="flex flex-wrap gap-1">
                <span className="hub-pill hub-pill-accent mono">role:{selectedRole.name}</span>
                {selectedRole.tags.map(t => <span key={t} className="hub-pill mono">{t}</span>)}
              </span>],
              ["Updated", <span className="tabular">{formatCompactDateTime(selectedRole.updatedAtMs)}</span>],
            ]} />
            <section className="grid gap-2">
              <h4 className="font-semibold">Hard constraints</h4>
              <PropertyList items={[
                ["Required Capabilities", selectedRole.routing.requiredCapabilities?.length ? (
                  <span className="flex flex-wrap gap-1">
                    {selectedRole.routing.requiredCapabilities.map(c => <span key={c} className="hub-pill mono">{c}</span>)}
                  </span>
                ) : <span className="text-muted">None</span>],
              ]} />
            </section>
            <section className="grid gap-2">
              <h4 className="font-semibold">Soft preferences</h4>
              <PropertyList items={[
                ["Preferred Worker", <span className="mono">{selectedRole.routing.preferredWorkerId ?? "No preference"}</span>],
                ["Preferred Harness", selectedRole.routing.preferredExecutorKind ?? "No preference"],
              ]} />
            </section>
            <section className="grid gap-2">
              <h4 className="font-semibold">Execution hints</h4>
              <PropertyList items={[
                ["Preferred Model", <span className="mono">{selectedRole.execution.preferredModel ?? "Harness default"}</span>],
                ["Completion Policy", selectedRole.execution.completionPolicy ?? "auto"],
              ]} />
            </section>
            <CommandBlock title="Submit with this Role" command={cliSnippet} label="Copy submit command"
              onCopy={() => onCopyText("Role submit command", cliSnippet)} />
          </>}
        </section>
      </MasterDetail>
    </SettingsDialog>
  );
}
