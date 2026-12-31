import { useDispatchSelector } from "../../state/DispatchContext";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { taskStateMeta } from "../../format";
import { isWorkerOnline } from "../../model/workerPresence";
import { Tooltip } from "../../shared/ui/Tooltip";

const MAX_CELLS = 12;

export function SlotBar({
  worker,
  assignments = [],
  onSelectTask,
}: {
  worker: WorkerRecord;
  assignments?: readonly SnapshotTaskSummary[];
  onSelectTask?: (id: string) => void;
}) {
  const byId = useDispatchSelector((s) => s.byId);
  const slots = worker.inventory?.slots;
  if (!slots) return null;
  const occupied = Math.min(slots, Math.max(worker.activeTasks, 0));
  const online = isWorkerOnline(worker);
  // Incomplete snapshots cannot tell us which gaps are free. Keep the total
  // here and the known task links in the occupied slots list below.
  const total = (
    <span className="fleet-slots" role="meter" aria-label="Worker capacity" data-continuous
      aria-valuenow={occupied} aria-valuemin={0} aria-valuemax={slots}>
      {occupied > 0 && <span data-busy style={{ flex: occupied }} />}
      {occupied < slots && <span style={{ flex: slots - occupied }} />}
    </span>
  );
  if (!online || worker.draining || slots > MAX_CELLS || worker.activeTasks > slots || assignments.length !== occupied) return total;
  const bySlot = new Map(assignments.map((task) => [task.slotId, task]));
  const cells = Array.from({ length: slots }, (_, i) => bySlot.get(`slot-${i + 1}`));
  if (cells.filter(Boolean).length !== occupied) return total;
  const segments = cells.map((task, i) => {
    if (!task) return <span key={i} />;
    const { label, tone } = taskStateMeta(task.status);
    const color = `var(--status-${tone}-fg)`;
    const handle = task.handle ?? byId.get(task.id)?.handle;
    const reference = handle ? `@${handle}` : `#${task.id.slice(-6)}`;
    const description = `Slot ${i + 1} · ${label} · ${reference} · ${task.title}`;
    if (!onSelectTask) return <span key={i} title={description} style={{ color }} data-busy={task.status} />;
    return (
      <Tooltip key={i} label={description}>
        <button type="button" aria-label={description} style={{ color }} data-busy={task.status} onClick={() => onSelectTask(task.id)} />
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
