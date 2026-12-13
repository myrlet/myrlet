import type { WorkerRecord } from "../../api/types";
import { workerLabel, isWorkerOnline } from "../../model/workerPresence";
import { WorkerStatusBadge } from "../StatusBadge";
import { harnessName } from "./WorkerInventory";
import { SlotBar } from "./SlotBar";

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
