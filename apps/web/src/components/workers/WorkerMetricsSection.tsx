import { Cpu, HardDrive, MemoryStick, type LucideIcon } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { diskUsedBytes, formatBytes, formatBytesPerSecond, formatCores, metricScopeLabel, ratioPercent } from "../../model/workerMetrics";

interface ReadingProps {
  icon: LucideIcon;
  label: string;
  used: number | null;
  capacity: number | null;
  format: (value: number | null) => string;
  free?: number | null;
}

function Reading({ icon: Icon, label, used, capacity, format, free }: ReadingProps) {
  if (used == null && capacity == null && free == null) return null;
  const percent = ratioPercent(used, capacity);
  return (
    <section className="resource-reading">
      <h4><Icon size={14} aria-hidden />{label}
        {percent !== null && <span className="tabular">{percent}%</span>}
      </h4>
      <div className="tabular">
        {used !== null ? <><strong>{format(used)}</strong>{capacity !== null && ` / ${format(capacity)}`}</>
          : free != null ? `${format(free)} free` : `${format(capacity)} capacity`}
      </div>
      {percent !== null && (
        <div className="worker-metric-bar" aria-hidden="true">
          <div className="worker-metric-bar-fill" data-warn={percent >= 85 || undefined} style={{ width: `${percent}%` }} />
        </div>
      )}
    </section>
  );
}

/** Heartbeat samples belong to the current Worker connection. */
export function WorkerMetricsSection({ worker, online }: { worker: WorkerRecord; online: boolean }) {
  const { latest, freshness } = worker.metrics;
  if (!online || !latest) {
    return <section className="fleet-telemetry" aria-label="Resources">
      <header><h3>Resources</h3><span>{online ? "No sample yet" : "Unavailable while offline"}</span></header>
    </section>;
  }
  const { cpu, memory, disk, sampledAtMs, scope } = latest;
  const { readBytesPerSecond: read, writeBytesPerSecond: write } = disk;
  const sampled = formatTimestamp(sampledAtMs);
  const showFree = disk.totalBytes !== null && disk.availableBytes !== null;
  const empty = [cpu.usageCores, cpu.capacityCores, memory.usedBytes, memory.capacityBytes,
    disk.totalBytes, disk.availableBytes, read, write].every(value => value == null);
  return (
    <section className="fleet-telemetry" aria-label="Resources" data-stale={freshness === "stale" || undefined}>
      <header>
        <h3>Resources</h3>
        <span className="lane-scope">{metricScopeLabel(scope)}</span>
        {freshness === "stale" && <span className="lane-stale">Stale</span>}
        <time className="tabular" title={`Sampled ${sampled}`}>Sampled {formatCompactDateTime(sampledAtMs, "second")}</time>
      </header>
      {empty && <span className="worker-metrics-notice">No measurements reported</span>}
      <div className="resource-readings">
        <Reading icon={Cpu} label="CPU" used={cpu.usageCores} capacity={cpu.capacityCores} format={formatCores} />
        <Reading icon={MemoryStick} label="Memory" used={memory.usedBytes} capacity={memory.capacityBytes} format={formatBytes} />
        <Reading icon={HardDrive} label="Disk" used={diskUsedBytes(disk)} capacity={disk.totalBytes}
          free={disk.availableBytes} format={formatBytes} />
      </div>
      {(showFree || read !== null || write !== null) && (
        <div className="worker-metric-io tabular">
          {disk.totalBytes === null && disk.availableBytes === null && <span>Disk I/O</span>}
          {showFree && <span>{formatBytes(disk.availableBytes)} free</span>}
          {read !== null && <span>Read {formatBytesPerSecond(read)}</span>}
          {write !== null && <span>Write {formatBytesPerSecond(write)}</span>}
        </div>
      )}
    </section>
  );
}
