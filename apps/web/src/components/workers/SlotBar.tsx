import { useDispatchFacts } from "../../state/DispatchContext";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { taskStateMeta } from "../../format";
import { isWorkerOnline } from "../../model/workerPresence";
import { Tooltip } from "../../shared/ui/Tooltip";

const MAX_CELLS = 12;

/** Use discrete cells only while individual slots remain distinguishable. */
export function CapacityBar({ occupied, slots, compact = false, aggregate = false, mix }: {
  occupied: number;
  slots: number;
  compact?: boolean;
  aggregate?: boolean;
  mix?: { running: number; idle: number; free: number; other: number; label: string };
}) {
  if (slots <= 0) return null;
  if (mix) return <span className="fleet-slots slot-mix" role="img" aria-label={mix.label} title={mix.label}>
    {(["running", "idle", "other", "free"] as const).map(state => mix[state] > 0 &&
      <span key={state} data-slot={state} style={{ flex: mix[state] }} />)}
  </span>;
  const continuous = aggregate || slots > MAX_CELLS;
  return (
    <span className="fleet-slots" role="meter" aria-label="Worker capacity" aria-hidden={compact || undefined}
      data-continuous={continuous || undefined}
      aria-valuenow={occupied} aria-valuemin={0} aria-valuemax={slots}>
      {!continuous ? (
        Array.from({ length: slots }, (_, i) => <span key={i} data-busy={i < occupied || undefined} />)
      ) : (
        <>
          {occupied > 0 && <span data-busy style={{ flex: occupied }} />}
          {occupied < slots && <span style={{ flex: slots - occupied }} />}
        </>
      )}
    </span>
  );
}

export function SlotBar({
  worker,
  assignments = [],
  onSelectTask,
}: {
  worker: WorkerRecord;
  assignments?: readonly SnapshotTaskSummary[];
  onSelectTask?: (id: string) => void;
}) {
  const { byId } = useDispatchFacts();
  const slots = worker.inventory?.slots;
  if (!slots) return null;
  const occupied = Math.min(slots, Math.max(worker.activeTasks, 0));
  const online = isWorkerOnline(worker);
  // Incomplete snapshots cannot tell us which gaps are free. Keep the total
  // here and the known task links in the occupied slots list below.
  const total = <CapacityBar occupied={occupied} slots={slots} aggregate />;
  if (slots > MAX_CELLS || assignments.length !== occupied || (!onSelectTask && !online)) return total;
  const bySlot = new Map(assignments.map((task) => [task.slotId, task]));
  const cells = Array.from({ length: slots }, (_, i) => bySlot.get(`slot-${i + 1}`));
  if (cells.filter(Boolean).length !== occupied) return total;
  const segments = cells.map((task, i) => {
    if (!task) return <span key={i} />;
    const { label, tone } = taskStateMeta(task);
    const color = online ? `var(--status-${tone}-fg)` : "var(--text-muted)";
    const handle = task.handle ?? byId.get(task.id)?.handle;
    const reference = handle ? `@${handle}` : `#${task.id.slice(-6)}`;
    const { completedSteps, knownSteps } = task.rounds;
    const description = `Slot ${i + 1} · ${online ? label : `Last reported ${label}`} · ${reference} · ${task.title}`;
    if (!onSelectTask) return <span key={i} title={description} style={{ background: color }} data-busy />;
    return (
      <Tooltip key={i} label={description}>
        <button type="button" aria-label={description} style={{ color }} data-busy onClick={() => onSelectTask(task.id)}>
          <span>{reference}</span>
          {knownSteps > 0 && <i aria-label={`${completedSteps}/${knownSteps} steps`}>
            <b style={{ width: `${Math.min(100, 100 * completedSteps / knownSteps)}%` }} />
          </i>}
        </button>
      </Tooltip>
    );
  });
  if (onSelectTask) {
    return <div className="fleet-slot-actions" role="group" aria-label="Worker capacity">{segments}</div>;
  }
  return (
    <span className="fleet-slots" role="meter" aria-label="Worker capacity"
      aria-valuenow={occupied} aria-valuemin={0} aria-valuemax={slots}>
      {segments}
    </span>
  );
}
