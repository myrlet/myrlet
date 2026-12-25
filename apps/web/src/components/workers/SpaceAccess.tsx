import { useEffect, useState } from "react";
import { Check, ChevronDown } from "lucide-react";
import { describeHubError } from "../../api/errors";
import type { SpaceAccessLevel, WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { spaceAccess } from "../../model/spaceAccess";
import { workerLabel } from "../../model/workerPresence";
import type { useSpaceGrants } from "../../state/useAccessFacts";
import { DropdownMenu, MenuRadio, MenuRadioGroup } from "../../shared/ui/DropdownMenu";

export interface SpaceAccessProps {
  readonly spaces: readonly TaskSpaceSummary[];
  readonly space: TaskSpaceSummary;
  readonly onChange: (space: string) => void;
  readonly grants: ReturnType<typeof useSpaceGrants>;
  /** Admin-only Space grant write callback; omitted for read-only sessions. */
  readonly onSetGrant?: (spaceId: string, workerId: string, level: SpaceAccessLevel | null) => Promise<void>;
}

const GRANT_OPTIONS: readonly { readonly value: "none" | SpaceAccessLevel; readonly label: string }[] = [
  { value: "none", label: "No grant" },
  { value: "read", label: "Read" },
  { value: "collaborate", label: "Collaborate" },
];

export function SpaceAccess({ worker, access }: { worker: WorkerRecord; access: SpaceAccessProps }) {
  const { spaces, space, onChange, grants, onSetGrant } = access;
  const level = spaceAccess(worker, space.id, grants.value);
  const implicit = space.id === "general";
  const general = !implicit && spaces.find(item => item.id === "general");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setError(null);
  }, [space.id, worker.workerId]);

  const currentGrant = grants.value?.spaceId === space.id
    ? grants.value.grants.find((row) => row.workerId === worker.workerId)?.level ?? "none"
    : null;
  const unavailable = grants.value !== undefined && grants.value?.spaceId !== space.id;
  const editable = Boolean(
    onSetGrant &&
    !implicit &&
    !worker.revoked &&
    worker.approval !== "revoked" &&
    currentGrant !== null,
  );

  const changeGrant = async (next: string): Promise<void> => {
    if (!onSetGrant || !editable || next === currentGrant) return;
    const target: SpaceAccessLevel | null = next === "none" ? null : (next as SpaceAccessLevel);
    setSaving(true);
    setError(null);
    try {
      await onSetGrant(space.id, worker.workerId, target);
    } catch (cause) {
      setError(describeHubError(cause, "Space access could not be updated."));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="runtime-part worker-access" aria-label="Space access">
      <header className="worker-section-head">
        <span className="worker-section-title">Space access</span>
        {spaces.length > 1 && <span className="worker-section-note tabular">{spaces.length} spaces</span>}
      </header>
      {spaces.length > 1 && spaces.length <= 8 && (
        <div className="flex flex-wrap gap-1 pb-2" role="group" aria-label="Quick switch Space">
          {spaces.map((item) => (
            <button
              key={item.id}
              type="button"
              className={item.id === space.id ? "hub-pill hub-pill-accent cursor-pointer" : "hub-pill cursor-pointer"}
              aria-pressed={item.id === space.id}
              title={item.id}
              onClick={() => onChange(item.id)}
            >
              {item.name}
            </button>
          ))}
        </div>
      )}
      <div className="worker-grant">
        <DropdownMenu label="Space access" align="start" className="space-picker-menu" trigger={
          <button type="button" className="bench-copy" title={space.id}
            aria-label={`Inspect access in ${space.name} (${space.id})`}>
            <span className="truncate">{space.name}</span><ChevronDown size={14} aria-hidden />
          </button>
        }>
          <MenuRadioGroup value={space.id} onValueChange={onChange}>
            {spaces.map((item) => <MenuRadio closeOnClick key={item.id} value={item.id} className="space-picker-option">
              <span aria-hidden>{item.id === space.id && <Check size={12} />}</span>
              <span className="truncate">{item.name}</span><span className="text-muted mono">{item.id}</span>
            </MenuRadio>)}
          </MenuRadioGroup>
        </DropdownMenu>
        {editable && level ? (
          <DropdownMenu label={`Space grant for ${workerLabel(worker)}`} align="end" className="space-picker-menu" trigger={
            <button
              type="button"
              className="bench-copy worker-grant-trigger"
              disabled={saving}
              aria-label={`Change ${space.name} access for ${workerLabel(worker)}`}
            >
              <span>{saving ? "Saving…" : level}</span>
              <ChevronDown size={13} aria-hidden />
            </button>
          }>
            <MenuRadioGroup value={currentGrant ?? "none"} onValueChange={(next) => void changeGrant(next)}>
              {GRANT_OPTIONS.map((option) => (
                <MenuRadio closeOnClick key={option.value} value={option.value} className="space-picker-option">
                  <span aria-hidden>{option.value === currentGrant && <Check size={12} />}</span>
                  <span>{option.label}</span>
                </MenuRadio>
              ))}
            </MenuRadioGroup>
          </DropdownMenu>
        ) : level ? <span>{level}</span> : grants.value === undefined
          ? <span role="status">Checking…</span>
          : <button className="bench-copy" type="button" onClick={grants.retry}>Retry</button>}
      </div>
      {general && <div className="worker-grant text-muted" title="Default Space access">
        <span className="truncate">{general.name} · Default</span><span>{spaceAccess(worker, general.id)}</span>
      </div>}
      {error && <p className="worker-section-note settings-hint-error" role="alert">{error}</p>}
      {level && <p className="worker-section-note">
        {level === "Revoked" ? "This Worker can no longer access the Hub."
          : implicit ? "Approved Workers can collaborate here by default."
          : level === "No grant" ? "No explicit grant for this Space."
          : level === "Read" ? "Includes task details and deliverables."
          : "Includes execution and live task collaboration."}
        {!implicit && !worker.revoked && worker.approval === "pending" && " Approval is required to claim tasks."}
        {worker.permissionTier === "owner" && !worker.revoked && " Owners can read tasks across Spaces."}
      </p>}
      {!level && unavailable && <p className="worker-section-note" role="alert">Space grants unavailable.</p>}
    </section>
  );
}
