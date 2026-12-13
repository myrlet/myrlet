/**
 * Group frames: the soft translucent frame a Task tree sits inside.
 *
 * The frame states the group's title, an aggregate progress bar with one
 * segment per Task in the group, and a collapse control. Its numbers are plain
 * counts of the Hub's six states — `finished` is "Ended", never success.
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
  "running",
  "starting",
  "idle",
  "closing",
  "queued",
  "held",
  "draft",
  "cancelled",
];

function segmentCounts(group: SpatialGroup): readonly { status: TaskStatus; count: number }[] {
  return SEGMENT_ORDER.flatMap((status) => {
    const count = group.counts[status];
    return count > 0 ? [{ status, count }] : [];
  });
}

function summaryText(counts: Readonly<Record<TaskStatus, number>>): string {
  const parts: string[] = [];
  if (counts.running > 0) parts.push(`${counts.running} running`);
  if (counts.starting > 0) parts.push(`${counts.starting} starting`);
  if (counts.idle > 0) parts.push(`${counts.idle} idle`);
  if (counts.closing > 0) parts.push(`${counts.closing} closing`);
  if (counts.queued > 0) parts.push(`${counts.queued} queued`);
  if (counts.held > 0) parts.push(`${counts.held} held`);
  if (counts.draft > 0) parts.push(`${counts.draft} draft`);
  if (counts.finished > 0) parts.push(`${counts.finished} finished`);
  if (counts.cancelled > 0) parts.push(`${counts.cancelled} cancelled`);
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
              <span className="atlas-group-summary tabular">{summaryText(group.counts)}</span>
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
                  title={`${segment.count} ${segment.status}`}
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
              <span>Independent tasks</span>
            </span>
            <span className="atlas-group-count tabular">
              {standaloneZone.count} {standaloneZone.count === 1 ? "task" : "tasks"}
            </span>
            <span className="header-spacer" />
            <span className="atlas-group-summary tabular">
              {summaryText(standaloneZone.counts)}
            </span>
          </div>
        </div>
      ) : null}
    </>
  );
}
