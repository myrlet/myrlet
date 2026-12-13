import type { WorkerRecord } from "../../api/types";
import { workerLabel, isWorkerOnline } from "../../model/workerPresence";
import { WorkerStatusBadge } from "../StatusBadge";
import { harnessName } from "./WorkerInventory";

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

export function WorkerRow({
  worker,
  selected,
  tabIndex,
  onSelect,
}: {
  worker: WorkerRecord;
  selected: boolean;
  tabIndex: number;
  onSelect: (id: string) => void;
}) {
  const name = workerLabel(worker);
  return (
    <button
      type="button"
      role="option"
      className="fleet-row grid w-full gap-2 rounded-control text-left text-secondary"
      aria-selected={selected}
      data-worker-id={worker.workerId}
      tabIndex={tabIndex}
      onClick={() => onSelect(worker.workerId)}
    >
      <span>
        <strong className="truncate" title={name}>
          {name}
        </strong>
        <WorkerStatusBadge online={worker.online} revoked={worker.revoked} approval={worker.approval} />
      </span>
      <span className="fleet-capacity tabular">
        {worker.activeTasks}/{worker.inventory?.slots ?? "—"} slots{!isWorkerOnline(worker) && " · last reported"}
        <SlotBar worker={worker} />
      </span>
      <span className="fleet-backends">
        {worker.inventory?.executors.map((e) => harnessName(e.kind)).join(" · ") || "—"}
        {!!worker.unknownCapabilities.length && <small>{worker.unknownCapabilities.length} unknown</small>}
      </span>
    </button>
  );
}
