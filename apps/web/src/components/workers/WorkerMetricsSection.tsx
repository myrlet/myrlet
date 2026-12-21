import "../../styles/worker-metrics.css";
import { Cpu, HardDrive, MemoryStick, type LucideIcon } from "lucide-react";

import { useWorkerSamples } from "../../state/WorkerSamples";
import type { WorkerMetricSampleRecord, WorkerRecord } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { diskWarning, diskUsedBytes, formatBytes, formatBytesPerSecond, formatCores, metricScopeLabel, ratioPercent } from "../../model/workerMetrics";

type History = readonly WorkerMetricSampleRecord[];
function MetricsSparkline({ history, value, label, format }: Pick<ReadingProps, "history" | "value" | "label" | "format">) {
  const points = history.map(s => ({ time: s.sampledAtMs, n: value(s) }));
  const recent = points.slice(points.map(p => p.n).lastIndexOf(null) + 1);
  if (recent.length < 2) return null;
  const values = recent.map(p => p.n!);
  const min = Math.min(...values), max = Math.max(...values);
  const start = recent[0].time, duration = recent.at(-1)!.time - start;
  if (duration <= 0) return null;
  const line = recent.map(({ time }, i) => {
    const x = 100 * (time - start) / duration;
    const y = max === min ? 10 : 18 - 16 * (values[i] - min) / (max - min);
    return `${x},${y}`;
  });
  const description = `${label} · ${values.length} samples · ${format(min)} – ${format(max)}`;
  return <svg className="metrics-sparkline" viewBox="0 0 100 20" preserveAspectRatio="none" role="img" aria-label={description}>
    <title>{description}</title>
    <polyline points={line.join(" ")} vectorEffect="non-scaling-stroke" />
  </svg>;
}

interface ReadingProps {
  history: History;
  value: (sample: WorkerMetricSampleRecord) => number | null;
  level?: ReturnType<typeof diskWarning>;
  icon: LucideIcon;
  label: string;
  used: number | null;
  capacity: number | null;
  format: (value: number | null) => string;
  free?: number | null;
}

function Reading({ icon: Icon, label, used, capacity, format, free, history, value, level }: ReadingProps) {
  if (used == null && capacity == null && free == null) return null;
  const percent = ratioPercent(used, capacity);
  return (
    <section className="resource-reading" data-level={level}>
      <h4><Icon size={14} aria-hidden />{label}
        {percent !== null && <span className="tabular">{percent}%</span>}
      </h4>
      <div className="tabular">
        {used !== null ? <><strong>{format(used)}</strong>{capacity !== null ? ` / ${format(capacity)}` : label === "Memory" ? " used" : null}</>
          : free != null ? `${format(free)} free` : `${format(capacity)} capacity`}
      </div>
      <MetricsSparkline history={history} value={value} format={format} label={label} />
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
  const history = useWorkerSamples(worker.workerId);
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
        <Reading history={history} value={s => s.cpu.usageCores} icon={Cpu} label="CPU" used={cpu.usageCores} capacity={cpu.capacityCores} format={formatCores} />
        <Reading history={history} value={s => s.memory.usedBytes} icon={MemoryStick} label="Memory" used={memory.usedBytes} capacity={memory.capacityBytes} format={formatBytes} />
        <Reading history={history} value={s => diskUsedBytes(s.disk)} level={diskWarning(disk)} icon={HardDrive} label="Disk" used={diskUsedBytes(disk)} capacity={disk.totalBytes}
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
