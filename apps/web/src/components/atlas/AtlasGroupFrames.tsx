/**
 * Group frames: the soft translucent frame a Task tree sits inside.
 *
 * The frame states the group's title, an aggregate progress bar with one
 * segment per observed state, and a collapse control. Its numbers are plain
 * counts of the Hub's states — `finished` is "Ended", never success.
 *
 * Collapsing only changes presentation: the frame shrinks to its summary card
 * and the child cards stop rendering. Nothing about the Tasks changes.
 */

import { ChevronRight, Layers } from "lucide-react";

import { TaskStatusIcon } from "../StatusBadge";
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
  readonly onToggleCollapse: (rootId: string) => void;
}

export function AtlasGroupFrames({
  groups,
  standaloneZone = null,
  onToggleCollapse,
}: AtlasGroupFramesProps) {
  return (
    <>
      {groups.map((group) => {
        const { segments, summary } = statusDistribution(group);
        const total = group.tasks.length;
        return (
          <div
            key={group.rootId}
            className="atlas-group-frame"
            data-collapsed={group.collapsed}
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
                title={group.collapsed ? `Expand this group · ${summary}` : "Collapse this group"}
                onClick={() => onToggleCollapse(group.rootId)}
              >
                <ChevronRight size={13} strokeWidth={1.75} aria-hidden="true" />
              </button>
              {!group.collapsed && <span className="atlas-group-title truncate" title={group.title}>
                {group.title}
              </span>}
              <span className="atlas-group-count tabular">
                {total} {total === 1 ? "task" : "tasks"}
              </span>
              <span className="header-spacer" />
              {group.collapsed ? (
                <span className="atlas-group-totals tabular" role="img" aria-label={summary} title={summary}>
                  {segments.map(({ status, count }) => (
                    <span key={status} title={`${count} ${status}`} data-status={status}>
                      <TaskStatusIcon status={status} size={14} />{count}
                    </span>
                  ))}
                </span>
              ) : <span className="atlas-group-summary tabular" title={summary}>{summary}</span>}
              <div
                className="atlas-group-bar"
                role="img"
                aria-label={`Task status distribution · ${summary}`}
              >
                {segments.map((segment) => (
                  <span
                    key={segment.status}
                    className="atlas-group-segment"
                    data-tone={segment.status}
                    data-status={segment.status}
                    style={{ flexGrow: segment.count }}
                    title={`${segment.count} ${segment.status}`}
                  />
                ))}
              </div>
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
