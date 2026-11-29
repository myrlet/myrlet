/**
 * Worker inventory predicates for the Workers & Pairing surface.
 *
 * A Worker's filter state is derived from live Hub facts only: `revoked` wins
 * over everything, an unapproved Worker is `pending`, and only an approved,
 * connected Worker is `online`. Search matches the displayed name, enrolled
 * ID, approval, and host facts.
 */

import type { WorkerRecord } from "../../api/types";

export type WorkerFilter = "all" | "pending" | "approved" | "offline" | "revoked";

export const WORKER_FILTERS: readonly {
  readonly value: WorkerFilter;
  readonly label: string;
}[] = [
  { value: "all", label: "All" },
  { value: "pending", label: "Pending" },
  { value: "approved", label: "Approved" },
  { value: "offline", label: "Offline" },
  { value: "revoked", label: "Revoked" },
];

export function workerState(worker: WorkerRecord): Exclude<WorkerFilter, "all"> {
  if (worker.revoked) {
    return "revoked";
  }
  if (worker.approval === "pending") {
    return "pending";
  }
  return worker.online ? "approved" : "offline";
}

export function workerPlatform(os: string): string {
  switch (os) {
    case "darwin":
    case "macos":
      return "macOS";
    case "linux":
      return "Linux";
    case "windows":
      return "Windows";
    default:
      return os;
  }
}

export function defaultWorkerName(worker: WorkerRecord): string {
  const platform = worker.host && workerPlatform(worker.host.os);
  const label = platform ? `${platform} worker` : "Worker";
  return `${label} · ${worker.workerId.slice(-5)}`;
}

export function workerMatchesQuery(worker: WorkerRecord, query: string): boolean {
  if (query === "") {
    return true;
  }
  // The Snapshot carries only connectivity and host facts, not scheduling Slots.
  const parts: string[] = [defaultWorkerName(worker), worker.workerId, worker.approval];
  const host = worker.host;
  if (host) {
    parts.push(host.os, host.arch, host.deploymentMode);
  }
  return parts.join(" ").toLowerCase().includes(query);
}

/** Mutually exclusive status totals use the same precedence as the fleet filter. */
export function workerCounts(workers: readonly WorkerRecord[]) {
  const totals = { online: 0, offline: 0, pending: 0, revoked: 0 };
  for (const worker of workers) {
    const state = workerState(worker);
    totals[state === "approved" ? "online" : state] += 1;
  }
  return totals;
}

/** Whether the latest report still waits for an Admin Apply. */
export function applyPending(worker: WorkerRecord): boolean {
  return worker.configurationPending;
}
