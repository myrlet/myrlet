import { GitBranch, List } from "lucide-react";
import type { KeyboardEvent, RefObject } from "react";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import { GlidingPill } from "../../shared/ui/GlidingPill";
import { PROJECTIONS } from "./chromeFacts";

/** Topology / List projection tabs with the shared gliding indicator. */
export function ProjectionSwitch({
  projection,
  suppressed,
  projectionRefs,
  onSelectProjection,
  onKeyDown,
}: {
  readonly projection: WorkspaceProjection;
  /** Documents or History hide the active indicator and clear pressed state. */
  readonly suppressed: boolean;
  readonly projectionRefs: RefObject<Map<WorkspaceProjection, HTMLButtonElement>>;
  readonly onSelectProjection: (projection: WorkspaceProjection) => void;
  readonly onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => void;
}) {
  const active = (id: WorkspaceProjection) => !suppressed && projection === id;
  return (
    <div
      className="projection-switch"
      role="tablist"
      aria-label="Workspace projection"
      data-active-projection={suppressed ? undefined : projection}
      onKeyDown={onKeyDown}
    >
      <GlidingPill activeKey={suppressed ? null : projection} />
      {PROJECTIONS.map(({ id, label }) => {
        const Icon = id === "list" ? List : GitBranch;
        return (
          <button key={id} type="button" role="tab" className="projection-switch-btn"
            ref={element => {
              if (element) projectionRefs.current.set(id, element);
              else projectionRefs.current.delete(id);
            }}
            id={`projection-${id}`} aria-controls="workspace-projection" aria-label={label} title={label}
            aria-selected={active(id)} data-active={active(id)} tabIndex={projection === id ? 0 : -1}
            onClick={() => onSelectProjection(id)}>
            <Icon size={16} strokeWidth={1.75} aria-hidden />
            <span>{label}</span>
          </button>
        );
      })}
    </div>
  );
}
