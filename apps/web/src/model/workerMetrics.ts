/**
 * Pure formatting and projection helpers for Worker resource metrics (#232).
 *
 * Truthfulness rules (`DESIGN.md` & Issue #232 F1/F6/F8):
 * - Unknown / `null` values always format as `"—"`, never `0`.
 * - Observed `0` stays `0` (`0c`, `0 B`, `0 B/s`).
 * - Never invent percentages when capacity is `null` or `<= 0`.
 * - `neverReported` is retention-relative ("No recent samples"), never an absolute claim.
 */

import type {
  DiskMetrics,
  MetricScope,
  MetricsFreshness,
  WorkerMetricSample,
  WorkerMetricsSummary,
} from "../api/types";

/** CPU capacity alone describes the machine, not a measured sample. */
export function hasMeasurement({ cpu, memory, disk }: WorkerMetricSample) {
  return [cpu.usageCores, memory.usedBytes, memory.capacityBytes, disk.totalBytes,
    disk.availableBytes, disk.readBytesPerSecond, disk.writeBytesPerSecond].some(value => value != null);
}

const BINARY_UNITS = ["B", "KiB", "MiB", "GiB", "TiB"] as const;

export function formatCores(cores: number | null): string {
  if (cores === null || !Number.isFinite(cores) || cores < 0) {
    return "—";
  }
  if (cores === 0) {
    return "0c";
  }
  if (cores < 10) {
    return `${Number(cores.toFixed(2))}c`;
  }
  return `${Number(cores.toFixed(1))}c`;
}

export function formatBytes(bytes: number | null): string {
  if (bytes === null || !Number.isFinite(bytes) || bytes < 0) {
    return "—";
  }
  if (bytes === 0) {
    return "0 B";
  }
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < BINARY_UNITS.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  if (unitIndex === 0) {
    return `${Math.round(value)} B`;
  }
  const decimals = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${Number(value.toFixed(decimals))} ${BINARY_UNITS[unitIndex]}`;
}

export function formatBytesPerSecond(rate: number | null): string {
  if (rate === null || !Number.isFinite(rate) || rate < 0) {
    return "—";
  }
  return `${formatBytes(rate)}/s`;
}

/** Integer usage percentage (0..100), or `null` when either bound is missing/invalid. */
export function ratioPercent(used: number | null, capacity: number | null): number | null {
  if (
    used === null ||
    capacity === null ||
    !Number.isFinite(used) ||
    !Number.isFinite(capacity) ||
    used < 0 ||
    capacity <= 0
  ) {
    return null;
  }
  return Math.min(100, Math.max(0, Math.round((used / capacity) * 100)));
}

/** Used bytes on the `MYRLET_HOME` filesystem when both bounds are reported. */
export function diskUsedBytes(disk: DiskMetrics): number | null {
  if (
    disk.totalBytes === null ||
    disk.availableBytes === null ||
    !Number.isFinite(disk.totalBytes) ||
    !Number.isFinite(disk.availableBytes)
  ) {
    return null;
  }
  return Math.max(0, disk.totalBytes - disk.availableBytes);
}

export function metricScopeLabel(scope: MetricScope): string {
  switch (scope) {
    case "container":
      return "Container";
    case "vm":
      return "VM";
    case "host":
      return "Host";
  }
}

export function metricsFreshnessLabel(freshness: MetricsFreshness): string {
  switch (freshness) {
    case "fresh":
      return "Fresh";
    case "stale":
      return "Stale";
    case "neverReported":
      return "No recent samples";
  }
}

/**
 * Longest spacing between neighbouring samples that still reads as one series.
 * Workers sample every 10 s and the freshness budget is 30 s; samples are best effort
 * and are dropped while offline, so a longer spacing is a gap, not a slope.
 */
export const METRIC_GAP_MS = 30_000;

/** `true` at index `i` when no sample was reported between samples `i - 1` and `i`. */
export function metricSampleGaps(samples: readonly { readonly sampledAtMs: number; readonly scope?: MetricScope }[]): boolean[] {
  return samples.map((sample, index) => {
    const previous = samples[index - 1];
    return !!previous && (sample.scope !== previous.scope || sample.sampledAtMs < previous.sampledAtMs ||
      sample.sampledAtMs - previous.sampledAtMs > METRIC_GAP_MS);
  });
}

export interface CompactWorkerMetrics {
  readonly cpuText: string | null;
  readonly memText: string | null;
  readonly diskFreeText: string | null;
  readonly stale: boolean;
  readonly hasAny: boolean;
}

/** Compact one-line summary for Worker Overview rows (zero extra fetches). */
export function compactWorkerMetricsSummary(
  metrics: WorkerMetricsSummary,
): CompactWorkerMetrics {
  const latest = metrics.latest;
  if (latest === null) {
    return {
      cpuText: null,
      memText: null,
      diskFreeText: null,
      stale: false,
      hasAny: false,
    };
  }
  const cpuText =
    latest.cpu.usageCores !== null
      ? latest.cpu.capacityCores !== null
        ? `${formatCores(latest.cpu.usageCores)}/${formatCores(latest.cpu.capacityCores)}`
        : formatCores(latest.cpu.usageCores)
      : null;
  const memText =
    latest.memory.usedBytes !== null
      ? latest.memory.capacityBytes !== null
        ? `${formatBytes(latest.memory.usedBytes)}/${formatBytes(latest.memory.capacityBytes)}`
        : formatBytes(latest.memory.usedBytes)
      : null;
  const diskFreeText =
    latest.disk.availableBytes !== null
      ? `${formatBytes(latest.disk.availableBytes)} free`
      : null;

  return {
    cpuText,
    memText,
    diskFreeText,
    stale: metrics.freshness === "stale",
    hasAny: cpuText !== null || memText !== null || diskFreeText !== null,
  };
}
