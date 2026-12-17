/**
 * Safe reads of a Worker's reported inventory.
 *
 * `worker.inventory` is `null` until the Worker's first `worker.hello`, so every
 * reader asks these helpers instead of assuming the fields exist. Absent
 * inventory means zero Slots and no executors — never a guessed capacity.
 */

import type { ExecutorKind, ExecutorInventory, OsFamily, WorkerRecord } from "../api/types";

export function workerSlots(worker: WorkerRecord): number {
  return worker.inventory?.slots ?? 0;
}

export function workerCapabilities(worker: WorkerRecord): readonly string[] {
  return worker.inventory?.capabilities ?? [];
}

export function workerExecutors(worker: WorkerRecord): readonly ExecutorInventory[] {
  return worker.inventory?.executors ?? [];
}

export function workerExecutorKinds(worker: WorkerRecord): readonly ExecutorKind[] {
  return workerExecutors(worker).map((executor) => executor.kind);
}

const OS_FAMILIES: Record<OsFamily, string> = {
  linux: "Linux",
  macos: "macOS",
  windows: "Windows",
  android: "Android",
  ios: "iOS",
};

/** Accept only the bounded canonical OS family values; anything else is unknown. */
export function normalizeOsFamily(value: unknown): OsFamily | null {
  return typeof value === "string" && Object.hasOwn(OS_FAMILIES, value)
    ? (value as OsFamily)
    : null;
}

export function osFamilyLabel(family: OsFamily): string {
  return OS_FAMILIES[family];
}

/** The Worker's reported OS family, or `null` when missing or unrecognized. */
export function workerOsFamily(worker: WorkerRecord): OsFamily | null {
  return normalizeOsFamily(worker.inventory?.osFamily);
}
