import { useRef } from "react";
import { ArrowUpRight, ChevronDown } from "lucide-react";
import type { SnapshotTaskSummary } from "../../api/types";
import { formatCount, slotLabel, taskStateMeta } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { Popover, type PopoverActions } from "../../shared/ui/Popover";
import { useDispatchInspect } from "../../state/DispatchContext";
import { useCardFactsSelector } from "../../state/TaskCardFacts";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { TaskStatusBadge } from "../StatusBadge";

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
  const trigger = useRef<HTMLButtonElement>(null);
  const popover = useRef<PopoverActions>(null);
  const inspect = useDispatchInspect();
  const workers = useCardFactsSelector((s) => s.workers);
  const roundsById = useCardFactsSelector((s) => s.roundsById);
  const workerMap = new Map(workers.map((w) => [w.workerId, w]));

  const active = tasks
    .filter((t) => !t.archivedAtMs && t.status in ACTIVE_ORDER)
    .sort((a, b) => (ACTIVE_ORDER[a.status] ?? 9) - (ACTIVE_ORDER[b.status] ?? 9));

  if (active.length === 0) return null;

  // Keep two compact counters in list order. A glyph represents only its own status.
  const summary = [...new Set(active.map(task => task.status))].slice(0, 2).map(status => ({
    status,
    count: formatCount(active.filter(task => task.status === status).length),
    label: taskStateMeta(status).label.toLowerCase(),
  }));
  const summaryParts = summary.map(({ count, label }) => `${count} ${label}`);

  function dismiss() {
    popover.current?.close();
    // The next surface must capture the stable opener, not this disappearing row.
    trigger.current?.focus({ preventScroll: true });
  }

  return (
    <Popover
      actionsRef={popover}
      label={`Active tasks in ${scope}`}
      className="running-now-popover"
      align="end"
      trigger={
        <button
          ref={trigger}
          type="button"
          className="running-now-trigger tabular"
          aria-label={`Active tasks · ${summaryParts.join(", ")}`}
          title={`Active tasks in ${scope} · ${summaryParts.join(" · ")}`}
        >
          {summary.map(({ status, count, label }) => (
            <span key={status} className="running-now-stat">
              <TaskStatusBadge state={status} variant="icon" />
              <span>{count}</span>
              <span className="running-now-word">{label}</span>
            </span>
          ))}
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
                onClick={() => {
                  dismiss();
                  inspect?.(task.id);
                }}
              >
                <TaskStatusBadge state={task.status} variant="icon" />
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
        <div className="running-now-foot">
          <button
            type="button"
            className="workspace-filter-clear"
            onClick={() => {
              dismiss();
              useWorkspaceStore.getState().openOverlay("list");
            }}
          >
            +{formatCount(active.length - 12)} more · Open task list
          </button>
        </div>
      )}
    </Popover>
  );
}
