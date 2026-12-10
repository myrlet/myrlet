/**
 * Worker Resources section for the Worker Detail Drawer (`#232`).
 *
 * Follows `DESIGN.md` & Issue #232 constraints:
 * - Monospace aligned metric readouts (`--font-mono`).
 * - Flat solid surfaces (no nested cards, no gradients/glows).
 * - Explicit scope (`Container` / `VM` / `Host`), freshness (`Fresh` / `Stale` /
 *   `No recent samples`), offline retained-history note, loading/error/truncated states.
 * - Unknown (`null`) renders as `"—"`, measured zero stays `0`.
 */

import { useMemo, useState } from "react";
import { Activity, Cpu, HardDrive, MemoryStick, RefreshCw } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";
import {
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
  metricsFreshnessLabel,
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
}: WorkerMetricsSectionProps) {
  const { latest, freshness } = worker.metrics;
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);

  const history = useWorkerMetricsHistory(
    worker.workerId,
    latest?.sampleSeq ?? null,
    onFetchMetricsHistory,
  );

  const activeSample =
    hoverIndex !== null && hoverIndex >= 0 && hoverIndex < history.samples.length
      ? history.samples[hoverIndex]!
      : latest;

  const isHovering =
    hoverIndex !== null && hoverIndex >= 0 && hoverIndex < history.samples.length;
  const isStale = freshness === "stale" || !online;

  const timestamps = useMemo(
    () => history.samples.map((sample) => sample.sampledAtMs),
    [history.samples],
  );
  const cpuSeries = useMemo(
    () => [
      {
        id: "cpu",
        values: history.samples.map((sample) => sample.cpu.usageCores),
        stroke: "var(--status-dispatched-fg)",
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

  const cpuPct = activeSample
    ? ratioPercent(activeSample.cpu.usageCores, activeSample.cpu.capacityCores)
    : null;
  const memPct = activeSample
    ? ratioPercent(activeSample.memory.usedBytes, activeSample.memory.capacityBytes)
    : null;
  const diskUsed = activeSample ? diskUsedBytes(activeSample.disk) : null;
  const diskPct = activeSample
    ? ratioPercent(diskUsed, activeSample.disk.totalBytes)
    : null;

  return (
    <section className="worker-drawer-section worker-metrics-section" aria-label="Worker resources">
      <header className="worker-section-head">
        <span className="worker-metrics-title-group">
          <span className="worker-section-title">Resources</span>
          {latest !== null ? (
            <span
              className="worker-metrics-scope-tag"
              title="Measured at the Worker execution boundary (cgroup, VM, or host), not per Task"
            >
              {metricScopeLabel(latest.scope)}
            </span>
          ) : null}
          {freshness !== "fresh" ? (
            <span
              className="worker-metrics-freshness-tag"
              data-freshness={freshness}
              title={
                freshness === "neverReported"
                  ? "No samples exist in the Hub retention window for this Worker"
                  : "Latest sample is older than the freshness threshold"
              }
            >
              {metricsFreshnessLabel(freshness)}
            </span>
          ) : null}
        </span>
        {latest !== null ? (
          <span
            className="worker-capacity-summary tabular"
            title={`Sampled ${new Date(latest.sampledAtMs).toLocaleString()} · Accepted ${new Date(latest.acceptedAtMs).toLocaleString()}`}
          >
            {isHovering && activeSample
              ? new Date(activeSample.sampledAtMs).toLocaleTimeString([], {
                  hour: "2-digit",
                  minute: "2-digit",
                  second: "2-digit",
                })
              : `Sampled ${formatRelativeTime(latest.sampledAtMs)}`}
          </span>
        ) : null}
      </header>

      {!online && latest !== null ? (
        <p className="worker-metrics-notice">
          Worker offline · showing retained history from Hub storage.
        </p>
      ) : null}

      {latest === null ? (
        <p className="worker-section-empty">
          No recent resource samples in the Hub retention window.
        </p>
      ) : (
        <div className="worker-metrics-grid" data-stale={isStale ? "true" : undefined}>
          {/* CPU */}
          <div className="worker-metric-row">
            <div className="worker-metric-head">
              <span className="worker-metric-label">
                <Cpu size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>CPU</span>
              </span>
              <span className="worker-metric-value mono">
                {formatCores(activeSample?.cpu.usageCores ?? null)}
                {activeSample?.cpu.capacityCores != null
                  ? ` / ${formatCores(activeSample.cpu.capacityCores)}`
                  : ""}
                {cpuPct !== null ? ` (${cpuPct}%)` : ""}
              </span>
            </div>
            <MeterBar percent={cpuPct} stale={isStale} />
          </div>

          {/* Memory */}
          <div className="worker-metric-row">
            <div className="worker-metric-head">
              <span className="worker-metric-label">
                <MemoryStick size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>Memory</span>
              </span>
              <span className="worker-metric-value mono">
                {formatBytes(activeSample?.memory.usedBytes ?? null)}
                {activeSample?.memory.capacityBytes != null
                  ? ` / ${formatBytes(activeSample.memory.capacityBytes)}`
                  : ""}
                {memPct !== null ? ` (${memPct}%)` : ""}
              </span>
            </div>
            <MeterBar percent={memPct} stale={isStale} />
          </div>

          {/* Disk & I/O */}
          <div className="worker-metric-row">
            <div className="worker-metric-head">
              <span
                className="worker-metric-label"
                title="MYRLET_HOME filesystem capacity and boundary/block-device I/O throughput"
              >
                <HardDrive size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>Disk</span>
              </span>
              <span className="worker-metric-value mono">
                {activeSample?.disk.availableBytes != null
                  ? `${formatBytes(activeSample.disk.availableBytes)} free`
                  : "—"}
                {activeSample?.disk.totalBytes != null
                  ? ` / ${formatBytes(activeSample.disk.totalBytes)}`
                  : ""}
              </span>
            </div>
            <MeterBar percent={diskPct} stale={isStale} />
            <div className="worker-metric-io mono">
              <span>R {formatBytesPerSecond(activeSample?.disk.readBytesPerSecond ?? null)}</span>
              <span aria-hidden="true">·</span>
              <span>W {formatBytesPerSecond(activeSample?.disk.writeBytesPerSecond ?? null)}</span>
            </div>
          </div>
        </div>
      )}

      {onFetchMetricsHistory ? (
        <div className="worker-metrics-history">
          <div className="worker-metrics-history-head">
            <span className="worker-metrics-history-label">
              <Activity size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>Trend</span>
              {history.loading ? (
                <span className="worker-metrics-loading" role="status">
                  Loading…
                </span>
              ) : null}
            </span>
            <div className="worker-metrics-windows" role="group" aria-label="Metrics time range">
              {METRICS_WINDOWS.map((win) => (
                <button
                  key={win.key}
                  type="button"
                  className="worker-metrics-win-btn"
                  data-active={history.windowKey === win.key ? "true" : undefined}
                  aria-pressed={history.windowKey === win.key}
                  onClick={() => {
                    setHoverIndex(null);
                    history.setWindowKey(win.key);
                  }}
                >
                  {win.label}
                </button>
              ))}
            </div>
          </div>

          {history.error !== null ? (
            <div className="worker-metrics-error" role="alert">
              <span>{history.error}</span>
              <button
                type="button"
                className="button button-sm button-ghost"
                onClick={history.retry}
              >
                <RefreshCw size={11} aria-hidden="true" />
                <span>Retry</span>
              </button>
            </div>
          ) : history.samples.length === 0 && !history.loading ? (
            <p className="worker-section-empty">
              No samples recorded in the last {history.windowKey}.
            </p>
          ) : history.samples.length > 0 ? (
            <div className="worker-sparklines">
              <div className="worker-sparkline-item">
                <span className="worker-sparkline-caption">CPU</span>
                <MetricsSparkline
                  label="CPU usage trend"
                  timestamps={timestamps}
                  series={cpuSeries}
                  maxBound={latest?.cpu.capacityCores ?? null}
                  activeIndex={hoverIndex}
                  onHoverIndex={setHoverIndex}
                />
              </div>
              <div className="worker-sparkline-item">
                <span className="worker-sparkline-caption">Memory</span>
                <MetricsSparkline
                  label="Memory usage trend"
                  timestamps={timestamps}
                  series={memSeries}
                  maxBound={latest?.memory.capacityBytes ?? null}
                  activeIndex={hoverIndex}
                  onHoverIndex={setHoverIndex}
                />
              </div>
              <div className="worker-sparkline-item">
                <span className="worker-sparkline-caption">Disk I/O</span>
                <MetricsSparkline
                  label="Disk read and write throughput trend"
                  timestamps={timestamps}
                  series={ioSeries}
                  activeIndex={hoverIndex}
                  onHoverIndex={setHoverIndex}
                />
              </div>
            </div>
          ) : null}

          {history.truncated ? (
            <p className="worker-metrics-notice">
              Showing earliest {history.samples.length} samples in this window; narrow the time range for full resolution.
            </p>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
