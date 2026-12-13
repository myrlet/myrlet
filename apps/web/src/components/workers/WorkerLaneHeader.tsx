import { Tooltip } from "../../shared/ui/Tooltip";
import { ArrowUpRight } from "lucide-react";
import type { WorkerRecord } from "../../api/types";
import { formatBytes, metricScopeLabel, ratioPercent } from "../../model/workerMetrics";
import { isWorkerOnline, isWorkerSchedulable, workerLabel } from "../../model/workerPresence";
import { shortWorkerId, workerState } from "./workerFilters";

export function WorkerLaneHeader({ worker, onSelect }: { worker: WorkerRecord; onSelect: () => void }) {
  const { latest, freshness } = worker.metrics;
  const online = isWorkerOnline(worker);
  const slots = worker.inventory?.slots;
  const cpu = latest && ratioPercent(latest.cpu.usageCores, latest.cpu.capacityCores);
  const metrics = [
    cpu != null && `CPU ${cpu}%`,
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
        onClick={onSelect}
      >
        <span className="lane-heading">
          <span className="connection-dot" data-state={online ? "online" : "offline"} />
          <strong className="truncate" title={workerLabel(worker)}>
            {workerLabel(worker)}
          </strong>
          <span className="lane-count">
            {isWorkerSchedulable(worker) ? `${worker.activeTasks}/${slots ?? "—"} running` : workerState(worker)}
          </span>
          <span className="mono" title={`Worker ID · ${worker.workerId}`}>
            {shortWorkerId(worker.workerId)}
          </span>
          {latest && <span className="lane-scope">{metricScopeLabel(latest.scope)}</span>}
        </span>
        <span className="lane-telemetry">
          {freshness === "stale" && <span className="lane-stale">Stale</span>}
          <span className="truncate" title={metrics}>
            {metrics || "No recent samples"}
          </span>
          <span>
            Inspect <ArrowUpRight size={12} />
          </span>
        </span>
      </button>
    </Tooltip>
  );
}
