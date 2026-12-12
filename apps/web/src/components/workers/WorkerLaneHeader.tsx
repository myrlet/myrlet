/**
 * Two-row identity and telemetry header for one Worker lane.
 *
 * Row 1: presence dot and display name, then the segmented Slot bar with the
 * running/total and free counts.
 * Row 2: the short Worker ID and every reported Executor's Backend/Model, then
 * the latest resource sample (scope, freshness, CPU, Memory, Disk, and, while
 * the lane is idle, sampled disk throughput in a separate footer).
 *
 * Truthfulness: a missing fact is hidden rather than rendered as zero, an
 * observed `0` stays `0`, a stale sample is labelled, and the resource scope is
 * always named. `workerId` is an identity, never a Host: no Host fact exists.
 */

import type { WorkerRecord } from "../../api/types";
import {
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
  ratioPercent,
} from "../../model/workerMetrics";
import { workerLabel } from "../../model/workerPresence";
import { shortWorkerId } from "./workerFilters";
import { harnessName } from "./WorkerInventory";

/** A very large reported capacity stays readable: the tail becomes a count. */
export const MAX_LANE_SLOT_SEGMENTS = 16;

export interface WorkerLaneHeaderProps {
  readonly worker: WorkerRecord;
  readonly online: boolean;
  readonly occupiedCount: number;
  readonly totalSlots: number;
  readonly freeCount: number;
  readonly onSelect: () => void;
}

function LaneMeter({
  percent,
  stale,
}: {
  readonly percent: number | null;
  readonly stale: boolean;
}) {
  if (percent === null) return null;
  return (
    <span className="worker-lane-meter" aria-hidden="true">
      <span
        className="worker-lane-meter-fill"
        data-tone={!stale && percent >= 85 ? "warn" : undefined}
        data-stale={stale ? "true" : undefined}
        style={{ width: `${percent}%` }}
      />
    </span>
  );
}

function WorkerLaneMetrics({
  worker,
}: {
  readonly worker: WorkerRecord;
}) {
  const latest = worker.metrics.latest;
  if (!latest) return null;

  const stale = worker.metrics.freshness === "stale";
  const cpuPercent = ratioPercent(latest.cpu.usageCores, latest.cpu.capacityCores);
  const memUsed = latest.memory.usedBytes;
  const diskFree = latest.disk.availableBytes;
  const diskTotal = latest.disk.totalBytes;
  const diskPercent = ratioPercent(diskUsedBytes(latest.disk), diskTotal);
  return (
    <span
      className="worker-lane-metrics"
      data-stale={stale ? "true" : undefined}
      data-scope={latest.scope}
      title={`Sampled ${new Date(latest.sampledAtMs).toLocaleString()} · ${metricScopeLabel(latest.scope)} scope`}
    >
      <span className="worker-lane-scope">{metricScopeLabel(latest.scope)}</span>
      {stale ? <span className="worker-lane-stale">Stale</span> : null}

      {cpuPercent !== null ? (
        <span
          className="worker-lane-metric"
          title={
            latest.cpu.capacityCores !== null
              ? `CPU ${formatCores(latest.cpu.usageCores)} of ${formatCores(latest.cpu.capacityCores)}`
              : "CPU usage"
          }
        >
          <span className="worker-lane-metric-label">CPU</span>
          <span className="tabular">{cpuPercent}%</span>
          <LaneMeter percent={cpuPercent} stale={stale} />
        </span>
      ) : null}

      {memUsed != null ? (
        <span className="worker-lane-metric" title="Memory used">
          <span className="worker-lane-metric-label">Mem</span>
          <span className="tabular">{formatBytes(memUsed)}</span>
        </span>
      ) : null}

      {diskFree != null || diskTotal != null ? (
        <span className="worker-lane-metric" title="MYRLET_HOME filesystem capacity">
          <span className="worker-lane-metric-label">Disk</span>
          <span className="tabular">
            {diskFree != null && diskTotal != null
              ? `${Number((diskFree / 2 ** 30).toFixed(1))}/${Number((diskTotal / 2 ** 30).toFixed(1))} GiB`
              : diskFree != null ? `${formatBytes(diskFree)} free` : `${formatBytes(diskTotal)} total`}
          </span>
          <LaneMeter percent={diskPercent} stale={stale} />
        </span>
      ) : null}

    </span>
  );
}

export function IdleThroughput({ worker }: { readonly worker: WorkerRecord }) {
  const disk = worker.metrics.latest?.disk;
  if (!disk || (disk.readBytesPerSecond == null && disk.writeBytesPerSecond == null)) return null;
  return <span className="worker-lane-io tabular" title="Sampled disk throughput">
    {disk.readBytesPerSecond != null && <span>R {formatBytesPerSecond(disk.readBytesPerSecond)}</span>}
    {disk.writeBytesPerSecond != null && <span>W {formatBytesPerSecond(disk.writeBytesPerSecond)}</span>}
  </span>;
}

export function WorkerLaneHeader({
  worker,
  online,
  occupiedCount,
  totalSlots,
  freeCount,
  onSelect,
}: WorkerLaneHeaderProps) {
  const executors = worker.inventory?.executors ?? [];
  const visibleSegments = Math.min(totalSlots, MAX_LANE_SLOT_SEGMENTS);
  const hiddenSegments = totalSlots - visibleSegments;

  return (
    <button
      type="button"
      className="worker-lane-header"
      onClick={onSelect}
      aria-label={`Inspect Worker ${workerLabel(worker)} — ${worker.inventory ? `${occupiedCount}/${totalSlots} running, ${freeCount} free` : "capacity not reported"}`}
      title={worker.inventory && worker.activeTasks > totalSlots ? `${worker.activeTasks} claims exceed the last reported capacity of ${totalSlots}` : undefined}
    >
      <span className="worker-lane-top">
        <span className="worker-lane-identity">
          <span
            className="connection-dot"
            data-state={online ? "online" : "offline"}
            aria-hidden="true"
          />
          <span className="worker-lane-name">{workerLabel(worker)}</span>
        </span>

        {worker.inventory && <span className="worker-lane-capacity">
          <span className="worker-slot-bar" aria-hidden="true">
            {Array.from({ length: visibleSegments }, (_, index) => (
              <span
                key={`segment-${worker.workerId}-${index}`}
                className="worker-slot-segment"
                data-state={index < occupiedCount ? "busy" : "free"}
              />
            ))}
            {hiddenSegments > 0 ? (
              <span className="worker-slot-overflow tabular">+{hiddenSegments}</span>
            ) : null}
          </span>
          <span className="worker-lane-running tabular">
            {occupiedCount}/{totalSlots} running
          </span>
          <span className="worker-lane-free tabular">{freeCount} free</span>
        </span>}
      </span>

      <span className="worker-lane-sub">
        <span className="worker-lane-meta" title={executors.map(e => `${harnessName(e.kind)} · ${e.models.join(", ") || "Harness default"}`).join(" / ")}>
          <span className="worker-lane-id mono" title={`Worker ID · ${worker.workerId}`}>
            {shortWorkerId(worker.workerId)}
          </span>
          {executors.map((executor, index) => (
            <span
              key={`${executor.kind}-${index}`}
              className="worker-lane-executor"
              title={`Backend: ${harnessName(executor.kind)}`}
            >
              <span className="worker-lane-executor-kind">{harnessName(executor.kind)}</span>
              <span className="mono">
                {executor.models.length > 0 ? executor.models.join(", ") : "Harness default"}
              </span>
            </span>
          ))}
        </span>

        <WorkerLaneMetrics worker={worker} />
      </span>
    </button>
  );
}
