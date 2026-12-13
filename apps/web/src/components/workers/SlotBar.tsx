import type { WorkerRecord } from "../../api/types";

export function SlotBar({ worker }: { worker: WorkerRecord }) {
  const slots = worker.inventory?.slots;
  if (!slots) return null;
  const running = Math.min(slots, Math.max(worker.activeTasks, 0));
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
}
