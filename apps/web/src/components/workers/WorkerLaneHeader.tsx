import { WorkerMark } from "./WorkerMark";
import { Tooltip } from "../../shared/ui/Tooltip";
import { ArrowUpRight, Cpu, HardDrive, MemoryStick } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatBytes, formatCores, metricScopeLabel, ratioPercent } from "../../model/workerMetrics";
import { isWorkerOnline, isWorkerSchedulable, workerLabel } from "../../model/workerPresence";
import { workerOsFamily } from "../../model/workerInventory";
import { SlotBar } from "./SlotBar";
import { shortWorkerId, workerState } from "./workerFilters";

export function WorkerLaneHeader({ worker, claims, onSelect }: {
  worker: WorkerRecord;
  claims: readonly SnapshotTaskSummary[];
  onSelect: () => void;
}) {
  const online = isWorkerOnline(worker);
  const latest = online ? worker.metrics.latest : null;
  const slots = worker.inventory?.slots;
  const occupancy = isWorkerSchedulable(worker) ? `${worker.activeTasks}/${slots ?? "—"} occupied` : workerState(worker);
  const statuses = ["running", "idle", "starting", "closing"].flatMap(status => {
    const count = claims.filter(task => task.status === status).length;
    return count ? [`${count} ${status}`] : [];
  }).join(" · ");
  const percent = latest && ratioPercent(latest.cpu.usageCores, latest.cpu.capacityCores);
  const cpu = percent != null ? `${percent}%` : latest?.cpu.usageCores != null ? formatCores(latest.cpu.usageCores) : null;
  const metrics = [
    cpu != null && `CPU ${cpu}`,
    latest?.memory.usedBytes != null && `Mem ${formatBytes(latest.memory.usedBytes)}`,
    latest?.disk.availableBytes != null && `Disk ${formatBytes(latest.disk.availableBytes)} free`,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <Tooltip label={`Inspect ${workerLabel(worker)}`}>
      <button
        type="button"
        className="worker-lane-header"
        aria-label={`Inspect Worker ${workerLabel(worker)}`}
        aria-description={[occupancy, statuses, metrics].filter(Boolean).join(" · ")}
        onClick={onSelect}
      >
        <span className="lane-heading">
          <span className="connection-dot" data-state={online ? "online" : "offline"} />
          <WorkerMark id={worker.workerId} label={workerLabel(worker)} osFamily={workerOsFamily(worker)} />
          <strong className="truncate" title={workerLabel(worker)}>
            {workerLabel(worker)}
          </strong>
          <span className="lane-count">{occupancy}</span>
          <span className="mono" title={`Worker ID · ${worker.workerId}`}>
            {shortWorkerId(worker.workerId)}
          </span>
          <span className="visually-hidden">Inspect</span><ArrowUpRight size={13} aria-hidden />
        </span>
        <span className="lane-allocation">
          {statuses && <span className="lane-claims truncate" title={`Tasks in this view · ${statuses}`}>{statuses}</span>}
          {isWorkerSchedulable(worker) && <SlotBar worker={worker} assignments={claims} />}
          {latest && worker.metrics.freshness === "stale" && <span className="lane-stale">Stale</span>}
          {latest && <span className="lane-scope">{metricScopeLabel(latest.scope)}</span>}
        </span>
        <span className="lane-telemetry tabular" title={metrics}>
          {online && !metrics && (latest ? "No usage reported" : "No sample yet")}
          {cpu != null && <span><Cpu size={13} aria-hidden />{cpu}</span>}
          {latest?.memory.usedBytes != null && <span><MemoryStick size={13} aria-hidden />{formatBytes(latest.memory.usedBytes)}</span>}
          {latest?.disk.availableBytes != null && <span><HardDrive size={13} aria-hidden />{formatBytes(latest.disk.availableBytes)} free</span>}
        </span>
      </button>
    </Tooltip>
  );
}
