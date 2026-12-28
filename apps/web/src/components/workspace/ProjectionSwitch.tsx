import { GitBranch, Layers } from "lucide-react";
import type { KeyboardEvent, RefObject } from "react";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import { GlidingPill } from "../../shared/ui/GlidingPill";
import { PROJECTIONS } from "./chromeFacts";

/** Topology / By Worker projection tabs with the shared gliding indicator. */
export function ProjectionSwitch({
  projection,
  suppressed,
  workerTooltip,
  projectionRefs,
  onSelectProjection,
  onKeyDown,
}: {
  readonly projection: WorkspaceProjection;
  /** Documents or History hide the active indicator and clear pressed state. */
  readonly suppressed: boolean;
  readonly workerTooltip: string;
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
      <button
        ref={(element) => {
          if (element === null) projectionRefs.current.delete("topology");
          else projectionRefs.current.set("topology", element);
        }}
        type="button"
        role="tab"
        id="projection-topology"
        aria-controls="workspace-projection"
        aria-label="Topology"
        aria-selected={active("topology")}
        tabIndex={projection === "topology" ? 0 : -1}
        className="projection-switch-btn"
        title="Topology"
        data-active={active("topology")}
        onClick={() => onSelectProjection("topology")}
      >
        <GitBranch size={16} strokeWidth={1.75} aria-hidden="true" />
        <span>{PROJECTIONS[0].label}</span>
      </button>
      <button
        ref={(element) => {
          if (element === null) projectionRefs.current.delete("workers");
          else projectionRefs.current.set("workers", element);
        }}
        type="button"
        role="tab"
        id="projection-workers"
        aria-controls="workspace-projection"
        aria-label="By Worker"
        aria-selected={active("workers")}
        tabIndex={projection === "workers" ? 0 : -1}
        className="projection-switch-btn"
        title={workerTooltip}
        aria-description={workerTooltip}
        data-active={active("workers")}
        onClick={() => onSelectProjection("workers")}
      >
        <Layers size={16} strokeWidth={1.75} aria-hidden="true" />
        <span>{PROJECTIONS[1].label}</span>
      </button>
    </div>
  );
}
