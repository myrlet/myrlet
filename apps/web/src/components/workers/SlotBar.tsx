import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { Tooltip } from "../../shared/ui/Tooltip";

export function SlotBar({
  worker,
  assignments = [],
  onSelectTask,
}: {
  worker: WorkerRecord;
  assignments?: readonly SnapshotTaskSummary[];
  onSelectTask?: (id: string) => void;
}) {
  const slots = worker.inventory?.slots;
  if (!slots) return null;
  const running = Math.min(slots, Math.max(worker.activeTasks, 0));
  if (!onSelectTask)
    return (
      <span
        className="fleet-slots"
        role="progressbar"
        aria-label="Worker capacity"
        aria-valuenow={running}
        aria-valuemin={0}
        aria-valuemax={slots}
      >
        {slots <= 48 ? (
          Array.from({ length: slots }, (_, i) => <span key={i} data-busy={i < running || undefined} />)
        ) : (
          <>
            <span data-busy style={{ flex: running }} />
            <span style={{ flex: slots - running }} />
          </>
        )}
      </span>
    );
  // Only real slot IDs can open tasks. A truncated Snapshot can leave some claims unnamed.
  const bySlot = new Map(assignments.map((task) => [task.slotId, task]));
  return (
    <div className="fleet-slot-actions" role="group" aria-label="Worker capacity">
      {Array.from({ length: slots }, (_, i) => {
        const slot = `slot-${i + 1}`;
        const task = bySlot.get(slot);
        if (task)
          return (
            <Tooltip key={slot} label={`Slot ${i + 1} · ${task.title}`}>
              <button
                type="button"
                aria-label={`Slot ${i + 1} · ${task.title}`}
                data-busy
                onClick={() => onSelectTask(task.id)}
              />
            </Tooltip>
          );
        return <span key={slot} />;
      })}
    </div>
  );
}
