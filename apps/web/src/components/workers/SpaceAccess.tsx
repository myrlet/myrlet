import { Check, ChevronDown } from "lucide-react";
import type { WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { spaceAccess } from "../../model/spaceAccess";
import type { useSpaceGrants } from "../../state/useAccessFacts";
import { DropdownMenu, MenuRadio, MenuRadioGroup } from "../../shared/ui/DropdownMenu";

export interface SpaceAccessProps {
  readonly spaces: readonly TaskSpaceSummary[];
  readonly space: TaskSpaceSummary;
  readonly onChange: (space: string) => void;
  readonly grants: ReturnType<typeof useSpaceGrants>;
}

export function SpaceAccess({ worker, access }: { worker: WorkerRecord; access: SpaceAccessProps }) {
  const { spaces, space, onChange, grants } = access;
  const level = spaceAccess(worker, space.id, grants.value);
  const implicit = space.id === "general";
  return (
    <section className="runtime-part worker-access" aria-label="Space access">
      <header className="worker-section-head"><span className="worker-section-title">Space access</span></header>
      <div className="worker-grant">
        <DropdownMenu label="Space access" align="start" className="space-picker-menu" trigger={
          <button type="button" className="bench-copy" title={space.id}
            aria-label={`Inspect access in ${space.name} (${space.id})`}>
            <span className="truncate">{space.name}</span><ChevronDown size={14} aria-hidden />
          </button>
        }>
          <MenuRadioGroup value={space.id} onValueChange={onChange}>
            {spaces.map(item => <MenuRadio closeOnClick key={item.id} value={item.id} className="space-picker-option">
              <span aria-hidden>{item.id === space.id && <Check size={12} />}</span>
              <span className="truncate">{item.name}</span><span className="text-muted mono">{item.id}</span>
            </MenuRadio>)}
          </MenuRadioGroup>
        </DropdownMenu>
        {level ? <span>{level}</span> : grants.value === null
          ? <button className="bench-copy" type="button" onClick={grants.retry}>Retry</button>
          : <span role="status">Checking…</span>}
      </div>
      {level && <p className="worker-section-note">
        {level === "Revoked" ? "This Worker can no longer access the Hub."
          : implicit ? "Approved Workers can collaborate here by default."
          : level === "No grant" ? "No explicit grant for this Space."
          : level === "Read" ? "Includes task details and deliverables."
          : level === "Execute" ? "Includes task reads and execution."
          : "Includes execution and live task collaboration."}
        {!implicit && !worker.revoked && worker.approval === "pending" && " Approval is required to claim tasks."}
        {worker.permissionTier === "owner" && !worker.revoked && " Owners can read tasks across Spaces."}
      </p>}
      {!level && grants.value === null && <p className="worker-section-note" role="alert">Space grants unavailable.</p>}
    </section>
  );
}
