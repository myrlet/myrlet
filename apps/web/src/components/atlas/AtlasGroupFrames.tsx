/**
 * Group frames: the soft translucent frame a Task tree sits inside.
 *
 * The frame states the group's title, an aggregate progress bar with one
 * segment per Task in the group, and a collapse control. Its numbers are plain
 * counts of the Hub's five states — `finished` is "Ended", never success.
 *
 * Collapsing only changes presentation: the frame shrinks to its summary card
 * and the child cards stop rendering. Nothing about the Tasks changes.
 */

import { ChevronDown, ChevronRight, Layers } from "lucide-react";

import type { TaskStatus } from "../../api/types";
import type { SpatialGroup, StandaloneZone } from "../spatialLayout";

/** One segment colour per state, keyed to the shared status tokens. */
const SEGMENT_ORDER: readonly TaskStatus[] = [
  "finished",
  "dispatched",
  "queued",
  "held",
  "cancelled",
];

function segmentCounts(group: SpatialGroup): readonly { status: TaskStatus; count: number }[] {
  return SEGMENT_ORDER.flatMap((status) => {
    const count = group.counts[status];
    return count > 0 ? [{ status, count }] : [];
  });
}

function summaryText(group: SpatialGroup): string {
  const parts: string[] = [];
  if (group.counts.finished > 0) parts.push(`${group.counts.finished} ended`);
  const running = group.counts.dispatched + group.counts.queued + group.counts.held;
  if (running > 0) parts.push(`${running} running`);
  if (group.counts.cancelled > 0) parts.push(`${group.counts.cancelled} cancelled`);
  return parts.join(" · ") || "No Tasks";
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
        const segments = segmentCounts(group);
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
                title={group.collapsed ? "Expand this group" : "Collapse this group"}
                onClick={() => onToggleCollapse(group.rootId)}
              >
                {group.collapsed ? (
                  <ChevronRight size={13} strokeWidth={1.75} aria-hidden="true" />
                ) : (
                  <ChevronDown size={13} strokeWidth={1.75} aria-hidden="true" />
                )}
              </button>
              <span className="atlas-group-title truncate" title={group.title}>
                {group.title}
              </span>
              <span className="atlas-group-count tabular">
                {total} {total === 1 ? "task" : "tasks"}
              </span>
              <span className="header-spacer" />
              <span className="atlas-group-summary tabular">{summaryText(group)}</span>
            </div>

            <div
              className="atlas-group-bar"
              role="img"
              aria-label={`Group progress: ${segments
                .map((segment) => `${segment.count} ${segment.status}`)
                .join(", ")}`}
            >
              {segments.map((segment) => (
                <span
                  key={segment.status}
                  className="atlas-group-segment"
                  data-tone={segment.status}
                  data-status={segment.status}
                  style={{ flexGrow: segment.count }}
                  title={`${segment.count} ${
                    segment.status === "finished" ? "ended" : segment.status
                  }`}
                />
              ))}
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
              <span>Standalone</span>
            </span>
            <span className="atlas-group-count tabular">
              {standaloneZone.count} {standaloneZone.count === 1 ? "task" : "tasks"}
            </span>
            <span className="header-spacer" />
            <span className="atlas-group-summary tabular">
              {[
                standaloneZone.counts.dispatched > 0
                  ? `${standaloneZone.counts.dispatched} active`
                  : null,
                standaloneZone.counts.queued > 0
                  ? `${standaloneZone.counts.queued} queued`
                  : null,
                standaloneZone.counts.finished > 0
                  ? `${standaloneZone.counts.finished} ended`
                  : null,
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          </div>
        </div>
      ) : null}
    </>
  );
}
