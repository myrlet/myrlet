import { ArrowUpRight, ChevronDown } from "lucide-react";
import type { SnapshotTaskSummary } from "../../api/types";
import { formatCount, slotLabel } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { Popover } from "../../shared/ui/Popover";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";

const ACTIVE_ORDER: Readonly<Record<string, number>> = {
  running: 0,
  starting: 1,
  held: 2,
  idle: 3,
  queued: 4,
};

export function RunningNowPill({
  tasks,
  scope,
}: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly scope: string;
}) {
  const { inspect } = useDispatchFacts();
  const { workers, roundsById } = useTaskCardFacts();
  const workerMap = new Map(workers.map((w) => [w.workerId, w]));

  const active = tasks
    .filter((t) => !t.archivedAtMs && t.kind === "execution" && t.status in ACTIVE_ORDER)
    .sort((a, b) => (ACTIVE_ORDER[a.status] ?? 9) - (ACTIVE_ORDER[b.status] ?? 9));

  if (active.length === 0) return null;

  const runningCount = active.filter((t) => t.status === "running" || t.status === "starting").length;
  const heldCount = active.filter((t) => t.status === "held").length;
  const idleCount = active.filter((t) => t.status === "idle").length;

  const summaryParts: string[] = [];
  if (runningCount) summaryParts.push(`${formatCount(runningCount)} running`);
  if (heldCount) summaryParts.push(`${formatCount(heldCount)} held`);
  if (!runningCount && !heldCount && idleCount) summaryParts.push(`${formatCount(idleCount)} idle`);
  if (summaryParts.length === 0) summaryParts.push(`${formatCount(active.length)} active`);

  return (
    <Popover
      label={`Active tasks in ${scope}`}
      className="running-now-popover"
      align="end"
      trigger={
        <button
          type="button"
          className="running-now-trigger tabular"
          aria-label={`Active tasks · ${summaryParts.join(", ")}`}
          title={`Active tasks in ${scope} · ${summaryParts.join(" · ")}`}
        >
          {runningCount > 0 && (
            <span className="running-now-stat">
              <i className="running-now-dot" data-tone="running" aria-hidden="true" />
              <span>{formatCount(runningCount)}</span>
              <span className="running-now-word">running</span>
            </span>
          )}
          {heldCount > 0 && (
            <span className="running-now-stat">
              <i className="running-now-dot" data-tone="held" aria-hidden="true" />
              <span>{formatCount(heldCount)}</span>
              <span className="running-now-word">held</span>
            </span>
          )}
          {runningCount === 0 && heldCount === 0 && (
            <span className="running-now-stat">
              <i className="running-now-dot" data-tone={idleCount > 0 ? "idle" : "queued"} aria-hidden="true" />
              <span>{formatCount(active.length)}</span>
              <span className="running-now-word">{idleCount > 0 ? "idle" : "active"}</span>
            </span>
          )}
          <ChevronDown size={12} className="running-now-chevron" aria-hidden="true" />
        </button>
      }
    >
      <div className="running-now-head">
        <span>Active in {scope}</span>
        <span className="tabular">{formatCount(active.length)}</span>
      </div>
      <ul className="running-now-list">
        {active.slice(0, 12).map((task) => {
          const plan = roundsById.get(task.id);
          const known = plan?.knownSteps ?? task.rounds.knownSteps;
          const completed = plan?.completedSteps ?? task.rounds.completedSteps;
          const worker = task.claimedWorkerId ? workerMap.get(task.claimedWorkerId) : undefined;
          const slot = slotLabel(task.slotId);
          const sub = [
            worker ? workerLabel(worker) : task.status === "held" ? "Blocked" : task.status === "queued" ? "Queued" : null,
            slot,
            plan?.focus,
          ]
            .filter(Boolean)
            .join(" · ");
          return (
            <li key={task.id}>
              <button
                type="button"
                className="running-now-item"
                onClick={() => inspect?.(task.id)}
              >
                <i className="running-now-dot" data-tone={task.status} aria-hidden="true" />
                <span className="running-now-item-body">
                  <span className="running-now-item-title">{task.title}</span>
                  {sub && <span className="running-now-item-sub">{sub}</span>}
                </span>
                {known > 0 && (
                  <span className="running-now-steps tabular">
                    {completed}/{known}
                  </span>
                )}
                <ArrowUpRight size={13} className="running-now-open" aria-hidden="true" />
              </button>
            </li>
          );
        })}
      </ul>
      {active.length > 12 && (
        <div className="running-now-head border-t border-subtle">
          <button
            type="button"
            className="workspace-filter-clear"
            onClick={() => useWorkspaceStore.getState().openOverlay("list")}
          >
            +{formatCount(active.length - 12)} more · Open task list
          </button>
        </div>
      )}
    </Popover>
  );
}
