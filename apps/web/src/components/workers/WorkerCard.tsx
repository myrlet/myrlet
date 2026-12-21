import { workerUsage } from "../../model/workerMetrics";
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
  const latest = isWorkerOnline(worker) ? worker.metrics.latest : null;
  return (
    <button
      type="button"
      role="option"
      className="fleet-row rounded-control text-left text-secondary"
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
        {worker.draining && <span className="worker-draining-tag">Draining</span>}
      </span>
      <span className="fleet-capacity tabular">
        {worker.activeTasks}/{worker.inventory?.slots ?? "—"} slots{!isWorkerOnline(worker) && " · last reported"}
        <SlotBar worker={worker} assignments={assignments} />
      </span>
      {latest && <span className="fleet-water" title={`Worker metrics · ${worker.metrics.freshness}`}>
        {workerUsage(latest).map(({ label, amount, percent, level }) => (
          <span key={label} data-level={level} title={amount}>
            {label} {percent == null ? amount : `${percent}%`}
            {percent != null && <i><b style={{ width: `${percent}%` }} /></i>}
          </span>
        ))}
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
