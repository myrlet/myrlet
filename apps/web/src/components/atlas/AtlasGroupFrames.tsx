/** Lightweight chain headers. A terminal status describes an endpoint, not a verdict. */
import { memo } from "react";
import { ChevronRight, Layers } from "lucide-react";

import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { age, liveActiveMs } from "../../model/dispatch";
import type { TaskStatus } from "../../api/types";
import type { SpatialGroup, StandaloneZone } from "../spatialLayout";

/** One segment colour per state, keyed to the shared status tokens. */
const SEGMENT_ORDER: readonly TaskStatus[] = [
  "running",
  "starting",
  "idle",
  "closing",
  "queued",
  "held",
  "draft",
  "finished",
  "cancelled",
];

function statusDistribution(group: SpatialGroup | StandaloneZone) {
  const segments = SEGMENT_ORDER.flatMap((status) => {
    const count = group.counts[status];
    return count > 0 ? [{ status, count }] : [];
  });
  const summary = segments.map(({ status, count }) => `${count} ${status}`).join(" · ") || "No Tasks";
  return { segments, summary };
}

export interface AtlasGroupFramesProps {
  readonly groups: readonly SpatialGroup[];
  readonly standaloneZone?: StandaloneZone | null;
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly onToggleCollapse: (group: SpatialGroup) => void;
}

function AtlasGroupFramesView({
  groups,
  standaloneZone = null,
  filteredOutIds,
  onToggleCollapse,
}: AtlasGroupFramesProps) {
  const { prs, observations } = useDispatchFacts();
  const now = useTaskCardFacts().nowMs ?? Date.now();
  return (
    <>
      {groups.map((group) => {
        const { summary } = statusDistribution(group);
        const jobs = group.tasks.filter(t => t.kind === "execution");
        const duration = jobs.reduce((sum,t) => sum + liveActiveMs(t, observations.get(t.id), now), 0);
        const links = new Set(jobs.flatMap(t => prs.get(t.id) ?? [])).size;
        const compact = group.ended && group.collapsed;
        const title = group.title;
        const rollup = <span className="atlas-rollup" title={`${summary} · Distinct linked PRs / executions · Loaded reports only`}>
          <span className="chain-dots" role="img" aria-label={summary}>
            {group.tasks.map(task => <i key={task.id} data-status={task.status} />)}
          </span>
          {jobs.length > 0 && <span>{links}/{jobs.length} PRs</span>}
          {!!duration && <span>{age(duration)} active</span>}
        </span>;
        const muted = compact && filteredOutIds && group.tasks.every(task => filteredOutIds.has(task.id));
        return (
          <div
            key={group.rootId}
            className="atlas-group-frame"
            data-collapsed={group.collapsed}
            data-ended={group.ended || undefined}
            data-filtered={muted ? "out" : undefined}
            style={{
              left: group.x,
              top: group.y,
              width: group.width,
              height: group.height,
            }}
          >
            <div className="atlas-group-head">
              <button
                type="button"
                className="atlas-group-toggle"
                aria-expanded={!group.collapsed}
                aria-label={`${group.collapsed ? "Expand" : "Collapse"} ${group.title}`}
                aria-description={summary}
                title={group.collapsed ? `${group.title} · ${summary}` : "Collapse this group"}
                onClick={() => onToggleCollapse(group)}
              >
                <ChevronRight size={13} strokeWidth={1.75} aria-hidden="true" />
                {compact && <><span className="atlas-group-title" title={title}>{title}</span>{rollup}</>}
              </button>
              {!compact && <>
                {!group.collapsed && <span className="atlas-group-title" title={title}>{title}</span>}
                {rollup}
              </>}
            </div>
          </div>
        );
      })}

      {standaloneZone !== null ? (
        <div
          className="atlas-standalone-zone"
          style={{
            left: standaloneZone.x,
            top: standaloneZone.y,
            width: standaloneZone.width,
            height: standaloneZone.height,
          }}
        >
          <div className="atlas-standalone-head">
            <span className="atlas-standalone-badge">
              <Layers size={11} strokeWidth={1.85} aria-hidden="true" />
              <span>Independent tasks</span>
            </span>
            <span className="atlas-group-count tabular">
              {standaloneZone.count} {standaloneZone.count === 1 ? "task" : "tasks"}
            </span>
            <span className="header-spacer" />
            <span className="atlas-group-summary tabular">
              {statusDistribution(standaloneZone).summary}
            </span>
          </div>
        </div>
      ) : null}
    </>
  );
}

export const AtlasGroupFrames = memo(AtlasGroupFramesView);
