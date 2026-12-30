import type { WorkerRecord } from "../api/types";

/** Connectivity is a live Hub fact. Persisted last-seen and metric timestamps may lag. */
export function isWorkerOnline(worker: WorkerRecord | undefined): boolean {
  return !!worker?.online && !worker.revoked;
}

/** Draining leaves existing claims online but blocks new ones. */
export function isWorkerSchedulable(worker: WorkerRecord): boolean {
  return isWorkerOnline(worker) && worker.approval === "approved" && !worker.draining;
}

/** Display name for a Worker, falling back to a short form of its ID. */
export function workerLabel(worker: WorkerRecord | undefined): string {
  if (worker === undefined) {
    return "";
  }
  const name = worker.name?.trim() ?? "";
  return name === "" ? `Worker ${worker.workerId.slice(-5)}` : name;
}
