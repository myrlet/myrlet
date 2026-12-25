/**
 * Pure formatting and projection helpers for Worker resource metrics (#232).
 *
 * Truthfulness rules (`docs/contributing/design.md` & Issue #232 F1/F6/F8):
 * - Unknown / `null` values always format as `"—"`, never `0`.
 * - Observed `0` stays `0` (`0c`, `0 B`, `0 B/s`).
 * - Never invent percentages when capacity is `null` or `<= 0`.
 */

import type { DiskMetrics, MetricScope, WorkerMetricSample } from "../api/types";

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

export function diskWarning(disk: DiskMetrics) {
  const used = diskUsedBytes(disk);
  if (used == null || !disk.totalBytes || disk.totalBytes < 0) return;
  const ratio = used / disk.totalBytes;
  return ratio > .8 ? "critical" : ratio > .65 ? "warning" : undefined;
}

function memoryWarning(memory: WorkerMetricSample["memory"]) {
  if (memory.usedBytes == null || !memory.capacityBytes || memory.capacityBytes <= 0) return;
  const ratio = memory.usedBytes / memory.capacityBytes;
  return ratio > 0.92 ? "critical" : ratio > 0.8 ? "warning" : undefined;
}

/** All capacity bars show use. Available disk space is a separate quantity. */
export function workerUsage({ cpu, memory, disk }: WorkerMetricSample) {
  return [
    { label: "CPU", percent: ratioPercent(cpu.usageCores, cpu.capacityCores), amount: formatCores(cpu.usageCores) },
    { label: "RAM", percent: ratioPercent(memory.usedBytes, memory.capacityBytes), amount: formatBytes(memory.usedBytes), level: memoryWarning(memory) },
    { label: "Disk", percent: ratioPercent(diskUsedBytes(disk), disk.totalBytes),
      amount: disk.availableBytes == null ? "—" : `${formatBytes(disk.availableBytes)} free`, level: diskWarning(disk) },
  ];
}
