import { Cpu, HardDrive, MemoryStick } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatRelativeTime, formatTimestamp } from "../../format";
import {
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
  metricsFreshnessLabel,
  ratioPercent,
} from "../../model/workerMetrics";

export interface WorkerMetricsSectionProps {
  readonly worker: WorkerRecord;
  readonly online: boolean;
}

function metricValue(used: number | null, capacity: number | null, percent: number | null,
  format: (value: number | null) => string) {
  if (capacity === null) return format(used);
  if (used === null) return `${format(capacity)} capacity`;
  return `${format(used)} / ${format(capacity)}${percent === null ? "" : ` (${percent}%)`}`;
}

function MeterBar({ percent, stale }: { readonly percent: number | null; readonly stale: boolean }) {
  if (percent === null) return null;
  const tone = !stale && percent >= 85 ? "warn" : "normal";
  return (
    <div className="worker-metric-bar" aria-hidden="true">
      <div
        className="worker-metric-bar-fill"
        data-tone={tone}
        data-stale={stale ? "true" : undefined}
        style={{ width: `${percent}%` }}
      />
    </div>
  );
}

/** Latest Heartbeat-carried sample only. There is no raw history query or chart. */
export function WorkerMetricsSection({ worker, online }: WorkerMetricsSectionProps) {
  const { latest, freshness } = worker.metrics;
  const activeSample = latest;
  const isStale = freshness === "stale" || !online;

  const cpuPct = activeSample ? ratioPercent(activeSample.cpu.usageCores, activeSample.cpu.capacityCores) : null;
  const memPct = activeSample
    ? ratioPercent(activeSample.memory.usedBytes, activeSample.memory.capacityBytes)
    : null;
  const diskUsed = activeSample ? diskUsedBytes(activeSample.disk) : null;
  const diskPct = activeSample ? ratioPercent(diskUsed, activeSample.disk.totalBytes) : null;

  const { cpu, memory, disk } = activeSample ?? {};
  const sampled = formatTimestamp(activeSample?.sampledAtMs);

  return (
    <section className="fleet-telemetry" aria-label="Host telemetry">
      <header>
        <h3>Host telemetry</h3>
        {activeSample && <span className="lane-scope">{metricScopeLabel(activeSample.scope)}</span>}
        {freshness !== "fresh" && <span>{metricsFreshnessLabel(freshness)}</span>}
        {activeSample && (
          <span className="tabular" title={sampled}>
            Sampled {formatRelativeTime(activeSample.sampledAtMs)}
          </span>
        )}
      </header>
      {!online && latest && (
        <p className="muted">Worker offline · showing the last sample received before disconnect.</p>
      )}
      <div className="fleet-charts grid gap-3">
        <section className="flex min-w-0 flex-col">
          <h4>
            <Cpu size={14} />
            CPU
          </h4>
          <strong>{metricValue(cpu?.usageCores ?? null, cpu?.capacityCores ?? null, cpuPct, formatCores)}</strong>
          <MeterBar percent={cpuPct} stale={isStale} />
        </section>
        <section className="flex min-w-0 flex-col">
          <h4>
            <MemoryStick size={14} />
            Memory
          </h4>
          <strong>{metricValue(memory?.usedBytes ?? null, memory?.capacityBytes ?? null, memPct, formatBytes)}</strong>
          <MeterBar percent={memPct} stale={isStale} />
          {memory?.usedBytes != null && memory.capacityBytes == null && (
            <span className="worker-metric-io">
              {activeSample?.scope === "container" ? "Container RSS" : "Memory in use"}
            </span>
          )}
        </section>
        <section className="flex min-w-0 flex-col">
          <h4>
            <HardDrive size={14} />
            Disk &amp; I/O
            {disk?.availableBytes != null && (
              <span className="metric-free tabular">{formatBytes(disk.availableBytes)} free</span>
            )}
          </h4>
          <strong>{metricValue(diskUsed, disk?.totalBytes ?? null, diskPct, formatBytes)}</strong>
          <MeterBar percent={diskPct} stale={isStale} />
          <div className="worker-metric-io metric-legend mono">
            <span title="Disk read throughput">
              Read {formatBytesPerSecond(disk?.readBytesPerSecond ?? null)}
            </span>
            <span title="Disk write throughput">
              Write {formatBytesPerSecond(disk?.writeBytesPerSecond ?? null)}
            </span>
          </div>
        </section>
      </div>
      {!latest && (
        <p className="muted">
          No recent samples: the next heartbeat from a connected Worker carries its latest sample.
        </p>
      )}
    </section>
  );
}
