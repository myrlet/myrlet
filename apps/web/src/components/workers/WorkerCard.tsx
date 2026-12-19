import { diskWarning, formatBytes, formatCores } from "../../model/workerMetrics";
import { resourceLevels } from "../../model/dispatch";
import { WorkerMark } from "./WorkerMark";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { workerLabel, isWorkerOnline } from "../../model/workerPresence";
import { workerOsFamily } from "../../model/workerInventory";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { SlotBar } from "./SlotBar";

export function WorkerRow({
  worker,
  grant,
  assignments,
  selected,
  tabIndex,
  onSelect,
}: {
  worker: WorkerRecord;
  grant?: string | null;
  assignments: readonly SnapshotTaskSummary[];
  selected: boolean;
  tabIndex: number;
  onSelect: (id: string) => void;
}) {
  const name = workerLabel(worker);
  const levels = resourceLevels(worker);
  const latest = worker.metrics?.latest;
  const measured = latest && { CPU: formatCores(latest.cpu.usageCores), RAM: formatBytes(latest.memory.usedBytes), disk: formatBytes(latest.disk.availableBytes) };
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
        <WorkerMark id={worker.workerId} label={name} osFamily={workerOsFamily(worker)} />
        <strong className="truncate" title={name}>
          {name}
        </strong>
        <WorkerStatusBadge online={worker.online} revoked={worker.revoked} approval={worker.approval} />
      </span>
      <span className="fleet-capacity tabular">
        {worker.activeTasks}/{worker.inventory?.slots ?? "—"} slots{!isWorkerOnline(worker) && " · last reported"}
        <SlotBar worker={worker} assignments={assignments} />
      </span>
      {latest && <span className="fleet-water" title={`Worker metrics · ${worker.metrics.freshness}`}>
        {(["CPU", "RAM", "disk"] as const).map(k => {
          const n = levels[k];
          return <span key={k} data-level={k === "disk" ? diskWarning(latest.disk) : undefined}>
            {k === "disk" ? "Disk free" : k} {n == null ? measured?.[k] : `${Math.round(n)}%`}
            {n != null && <i><b style={{ width: `${n}%` }} /></i>}
          </span>;
        })}
        {worker.metrics.freshness !== "fresh" && <small>Stale</small>}
      </span>}
      <span className="fleet-backends">
        {worker.inventory?.executors.length ? worker.inventory.executors.map(({ kind }) => (
          <span key={kind} className="worker-harness-pill-icon" title={harnessName(kind)}>
            <HarnessGlyph kind={kind} /><span className="visually-hidden">{harnessName(kind)}</span>
          </span>
        )) : "—"}
        {grant && <span className="worker-grant-level">{grant}</span>}
        {!!worker.unknownCapabilities.length && <small>{worker.unknownCapabilities.length} unknown</small>}
      </span>
    </button>
  );
}
