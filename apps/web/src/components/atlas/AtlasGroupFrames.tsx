/**
 * Group frames: the soft translucent frame a Task tree sits inside.
 *
 * The frame states the group's title, an aggregate progress bar with one
 * segment per observed state, and a collapse control. Its numbers are plain
 * counts of the Hub's states — `finished` is "Ended", never success.
 *
 * Active groups retain their upstream card when closed. An ended group only
 * needs one disclosure row. Neither action changes the Tasks.
 */

import { ChevronRight, Layers } from "lucide-react";

import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { age, liveActiveMs, minutes } from "../../model/dispatch";
import { tokenCount } from "../../model/triage";
import { formatTokens } from "../taskDetail/TokenUsage";
import { taskDisplayTitle } from "../../model/taskDisplay";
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
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly onToggleCollapse: (group: SpatialGroup) => void;
}

export function AtlasGroupFrames({
  groups,
  standaloneZone = null,
  filteredOutIds,
  onToggleCollapse,
}: AtlasGroupFramesProps) {
  const { estimates, prs, observations } = useDispatchFacts();
  const now = useTaskCardFacts().nowMs ?? Date.now();
  return (
    <>
      {groups.map((group) => {
        const { segments, summary } = statusDistribution(group);
        const total = group.tasks.length;
        const jobs = group.tasks.filter(t => t.kind === "execution");
        const pending = jobs.filter(t => !["finished", "cancelled"].includes(t.status)).map(t => estimates.get(t.id)?.finish);
        const duration = jobs.reduce((sum,t) => sum + liveActiveMs(t, observations.get(t.id), now), 0);
        const usage = jobs.flatMap(t => tokenCount(t.rounds.usage) ?? []);
        const links = new Set(jobs.flatMap(t => prs.get(t.id) ?? [])).size;
        const totals = [duration ? `${age(duration)} active` : "", usage.length ? `${formatTokens(usage.reduce((a,b) => a+b,0))} tok` : "",
          links ? `${links}/${jobs.length} PRs` : "", pending.length && pending.every(Boolean) ? `~${minutes(Math.max(...pending as number[]))} left` : ""].filter(Boolean).join(" · ");
        const compact = group.ended && group.collapsed;
        const chain = !group.collapsed && total > 2 && group.tasks.every((task, i) =>
          i === 0 || task.dependencies.some(d => d.taskId === group.tasks[i - 1].id));
        const title = chain ? `${group.title} → ${taskDisplayTitle(group.tasks[total - 1])}` : group.title;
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
                {compact && <>
                  <span className="atlas-group-title truncate">{group.title}</span>
                  <span className="atlas-group-count tabular">{segments.length ? summary : `${total} ended`}</span>
                </>}
              </button>
              {!compact && <>
                {!group.collapsed && <span className="atlas-group-title truncate" title={title}>
                  {title}
                </span>}
                <span className="atlas-group-count tabular">
                  {total} {total === 1 ? "task" : "tasks"}
                </span>
                <span className="header-spacer" />
                {totals && <span className="atlas-rollup truncate" title={`${totals} · Distinct linked PRs / executions · Loaded reports only · Estimate excludes queue and review waits`}>{totals}</span>}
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
