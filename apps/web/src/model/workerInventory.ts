/**
 * Safe reads of a Worker's reported inventory.
 *
 * `worker.inventory` is `null` until the Worker's first `worker.hello`, so every
 * reader asks these helpers instead of assuming the fields exist. Absent
 * inventory means zero Slots and no executors — never a guessed capacity.
 */

import type { ExecutorKind, WorkerRecord } from "../api/types";

export function workerSlots(worker: WorkerRecord): number {
  return worker.inventory?.slots ?? 0;
}

export function workerCapabilities(worker: WorkerRecord): readonly string[] {
  return worker.inventory?.capabilities ?? [];
}

export function workerExecutorKinds(worker: WorkerRecord): readonly ExecutorKind[] {
  return worker.inventory?.executorKinds ?? [];
}
