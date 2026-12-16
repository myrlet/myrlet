import { useMemo, useState } from "react";
import { Cpu, HardDrive, MemoryStick, RefreshCw } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatRelativeTime, formatTimestamp } from "../../format";
import {
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
  metricsFreshnessLabel,
  metricSampleGaps,
  ratioPercent,
} from "../../model/workerMetrics";
import { MetricsSparkline } from "./MetricsSparkline";
import {
  METRICS_WINDOWS,
  useWorkerMetricsHistory,
  type FetchWorkerMetricsHistory,
} from "./useWorkerMetricsHistory";

export interface WorkerMetricsSectionProps {
  readonly worker: WorkerRecord;
  readonly online: boolean;
  readonly onFetchMetricsHistory?: FetchWorkerMetricsHistory;
  /** Changes when the live stream (re)opens or the operator refreshes; reloads history. */
  readonly refreshRevision?: number;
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

export function WorkerMetricsSection({
  worker,
  online,
  onFetchMetricsHistory,
  refreshRevision,
}: WorkerMetricsSectionProps) {
  const { latest, freshness } = worker.metrics;
  const [hoverSeq, setHoverSeq] = useState<number | null>(null);

  const history = useWorkerMetricsHistory(
    worker.workerId,
    latest?.sampleSeq ?? null,
    onFetchMetricsHistory,
    refreshRevision,
  );

  // Share the sample identity across all three charts, even as the time window slides.
  const index = hoverSeq == null ? -1 : history.samples.findIndex((sample) => sample.sampleSeq === hoverSeq);
  const hoverIndex = index < 0 ? null : index;
  const isHovering = hoverIndex !== null;
  const activeSample = isHovering ? history.samples[hoverIndex] : latest;
  const setHoverIndex = (i: number | null) =>
    setHoverSeq(i == null ? null : (history.samples[i]?.sampleSeq ?? null));
  const isStale = freshness === "stale" || !online;

  const timestamps = useMemo(() => history.samples.map((sample) => sample.sampledAtMs), [history.samples]);
  const gaps = useMemo(() => metricSampleGaps(history.samples), [history.samples]);
  const cpuSeries = useMemo(
    () => [
      {
        id: "cpu",
        values: history.samples.map((sample) => sample.cpu.usageCores),
        stroke: "var(--status-running-fg)",
      },
    ],
    [history.samples],
  );
  const memSeries = useMemo(
    () => [
      {
        id: "mem",
        values: history.samples.map((sample) => sample.memory.usedBytes),
        stroke: "var(--accent)",
      },
    ],
    [history.samples],
  );
  const ioSeries = useMemo(
    () => [
      {
        id: "read",
        values: history.samples.map((sample) => sample.disk.readBytesPerSecond),
        stroke: "var(--status-online-fg)",
      },
      {
        id: "write",
        values: history.samples.map((sample) => sample.disk.writeBytesPerSecond),
        stroke: "var(--status-queued-fg)",
      },
    ],
    [history.samples],
  );

  const cpuPct = activeSample ? ratioPercent(activeSample.cpu.usageCores, activeSample.cpu.capacityCores) : null;
  const memPct = activeSample
    ? ratioPercent(activeSample.memory.usedBytes, activeSample.memory.capacityBytes)
    : null;
  const diskUsed = activeSample ? diskUsedBytes(activeSample.disk) : null;
  const diskPct = activeSample ? ratioPercent(diskUsed, activeSample.disk.totalBytes) : null;

  const { cpu, memory, disk } = activeSample ?? {};
  const sampled = formatTimestamp(activeSample?.sampledAtMs);
  const chart = (
    label: string,
    series: typeof cpuSeries,
    formatScale: (value: number) => string,
    maxBound?: number | null,
  ) => {
    if (history.loading)
      return (
        <div
          className="trend-skeleton rounded-control bg-well motion-safe:animate-pulse"
          aria-label="Loading trend"
        />
      );
    if (!history.samples.length) return null;
    return (
      <MetricsSparkline
        label={label}
        timestamps={timestamps}
        window={history.window}
        series={series}
        gaps={gaps}
        maxBound={maxBound}
        formatScale={formatScale}
        activeIndex={hoverIndex}
        onHoverIndex={setHoverIndex}
      />
    );
  };
  return (
    <section className="fleet-telemetry" aria-label="Host telemetry">
      <header>
        <h3>Host telemetry</h3>
        {activeSample && <span className="lane-scope">{metricScopeLabel(activeSample.scope)}</span>}
        {freshness !== "fresh" && <span>{metricsFreshnessLabel(freshness)}</span>}
        {activeSample && (
          <span className="tabular" title={sampled}>
            {isHovering
              ? sampled.slice(5)
              : `Sampled ${formatRelativeTime(activeSample.sampledAtMs)}`}
          </span>
        )}
        {onFetchMetricsHistory && (
          <div className="worker-metrics-windows" role="group" aria-label="Metrics time range">
            {METRICS_WINDOWS.map((win) => (
              <button
                type="button"
                className="worker-metrics-win-btn"
                key={win.key}
                data-active={win.key === history.windowKey || undefined}
                aria-pressed={win.key === history.windowKey}
                onClick={() => {
                  setHoverIndex(null);
                  history.setWindowKey(win.key);
                }}
              >
                {win.label}
              </button>
            ))}
          </div>
        )}
      </header>
      {!online && latest && <p className="muted">Worker offline · showing retained history from Hub storage.</p>}
      <div className="fleet-charts grid gap-3" aria-busy={history.loading}>
        <section className="flex min-w-0 flex-col">
          <h4>
            <Cpu size={14} />
            CPU
          </h4>
          <strong>
            {formatCores(cpu?.usageCores ?? null)}
            {cpu?.capacityCores != null && ` / ${formatCores(cpu.capacityCores)}`}
            {cpuPct !== null && ` (${cpuPct}%)`}
          </strong>
          <MeterBar percent={cpuPct} stale={isStale} />
          {chart("CPU usage trend", cpuSeries, formatCores, latest?.cpu.capacityCores)}
        </section>
        <section className="flex min-w-0 flex-col">
          <h4>
            <MemoryStick size={14} />
            Memory
          </h4>
          <strong>
            {formatBytes(memory?.usedBytes ?? null)}
            {memory?.capacityBytes != null && ` / ${formatBytes(memory.capacityBytes)}`}
            {memPct !== null && ` (${memPct}%)`}
          </strong>
          <MeterBar percent={memPct} stale={isStale} />
          {memory?.usedBytes != null && memory.capacityBytes == null && (
            <span className="worker-metric-io">
              {activeSample?.scope === "container" ? "Container RSS" : "Memory in use"}
            </span>
          )}
          {chart("Memory usage trend", memSeries, formatBytes, latest?.memory.capacityBytes)}
        </section>
        <section className="flex min-w-0 flex-col">
          <h4>
            <HardDrive size={14} />
            Disk &amp; I/O
            {disk?.availableBytes != null && <span className="metric-free tabular">{formatBytes(disk.availableBytes)} free</span>}
          </h4>
          <strong>
            {formatBytes(diskUsed)}
            {disk?.totalBytes != null && ` / ${formatBytes(disk.totalBytes)}`}
            {diskPct !== null && ` (${diskPct}%)`}
          </strong>
          <MeterBar percent={diskPct} stale={isStale} />
          <div className="worker-metric-io metric-legend mono">
            <span title="Disk read throughput"><i style={{ background: ioSeries[0].stroke }} />Read {formatBytesPerSecond(disk?.readBytesPerSecond ?? null)}</span>
            <span title="Disk write throughput"><i style={{ background: ioSeries[1].stroke }} />Write {formatBytesPerSecond(disk?.writeBytesPerSecond ?? null)}</span>
          </div>
          {chart("Disk read and write throughput trend", ioSeries, formatBytesPerSecond)}
        </section>
      </div>
      {history.error ? (
        <div className="worker-metrics-error" role="alert">
          <span>{history.error}</span>
          <button type="button" className="button button-sm" onClick={history.retry}>
            <RefreshCw size={12} />
            Retry
          </button>
        </div>
      ) : (
        !history.loading &&
        !history.samples.length &&
        (onFetchMetricsHistory || !latest) && (
          <p className="muted">
            {onFetchMetricsHistory
              ? `No samples recorded in the last ${history.windowKey}.`
              : "No recent resource samples in the Hub retention window."}
          </p>
        )
      )}
      {history.truncated && (
        <p className="worker-metrics-notice">
          Partial history · {history.samples.length.toLocaleString()} samples loaded. Select a shorter range.
        </p>
      )}
    </section>
  );
}
