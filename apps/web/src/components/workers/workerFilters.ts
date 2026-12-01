/**
 * Worker inventory predicates for the Workers & Pairing surface.
 *
 * A Worker's filter state is derived from live Hub facts only: `revoked` wins
 * over everything, an unapproved Worker is `pending`, and only an approved,
 * connected Worker is `online`. Search matches the Worker ID, the Hub-stored
 * name and roles, and the reported inventory (capabilities, unknown
 * capabilities, and executor kinds). Nothing here infers health or a verdict.
 */

import type { WorkerRecord } from "../../api/types";
import { workerCapabilities, workerExecutorKinds, workerSlots } from "../../model/workerInventory";
import { workerLabel } from "../../model/workerPresence";

export type WorkerFilter = "all" | "pending" | "approved" | "offline" | "revoked";

export const WORKER_FILTERS: readonly {
  readonly value: WorkerFilter;
  readonly label: string;
}[] = [
  { value: "all", label: "All" },
  { value: "approved", label: "Online" },
  { value: "offline", label: "Offline" },
  { value: "pending", label: "Pending" },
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

export function workerMatchesQuery(worker: WorkerRecord, query: string): boolean {
  if (query === "") {
    return true;
  }
  const parts: string[] = [
    worker.workerId,
    worker.approval,
    worker.permissionTier,
    worker.name ?? "",
    ...worker.roles,
    ...workerCapabilities(worker),
    ...worker.unknownCapabilities,
    ...workerExecutorKinds(worker),
  ];
  return parts.join(" ").toLowerCase().includes(query);
}

export interface WorkerCounts {
  readonly registered: number;
  readonly online: number;
  readonly offline: number;
  readonly pending: number;
  readonly revoked: number;
  readonly slots: number;
}

/**
 * KPI facts: revoked Workers are registered but neither online, offline, nor
 * pending; only an approved, connected Worker counts as online. `slots` is the
 * reported Slot-count total, which is the whole capacity fact.
 */
export function workerCounts(workers: readonly WorkerRecord[]): WorkerCounts {
  let online = 0;
  let offline = 0;
  let pending = 0;
  let revoked = 0;
  let slots = 0;
  for (const worker of workers) {
    if (worker.revoked) {
      revoked += 1;
    } else if (worker.approval === "pending") {
      pending += 1;
    } else if (worker.online) {
      online += 1;
    } else {
      offline += 1;
    }
    slots += workerSlots(worker);
  }
  return { registered: workers.length, online, offline, pending, revoked, slots };
}

/** The count each status filter would show, derived from the same KPI facts. */
export function workerFilterCounts(counts: WorkerCounts): Record<WorkerFilter, number> {
  return {
    all: counts.registered,
    approved: counts.online,
    pending: counts.pending,
    offline: counts.offline,
    revoked: counts.revoked,
  };
}

/**
 * Fleet Slot capacity: the reported Slot total and the free remainder after the
 * Hub-authoritative `activeTasks` claims. Free never goes negative even when a
 * stale Snapshot reports more claims than capacity.
 */
export function workerSlotsFree(workers: readonly WorkerRecord[]): {
  readonly free: number;
  readonly total: number;
} {
  let total = 0;
  let active = 0;
  for (const worker of workers) {
    total += workerSlots(worker);
    active += Math.max(0, worker.activeTasks);
  }
  return { free: Math.max(0, total - active), total };
}

/** The short Worker ID suffix shown as a glanceable second line. */
export function shortWorkerId(workerId: string): string {
  return workerId.slice(-5);
}

/**
 * Presentation ordering only: online first, then pending, offline, and revoked;
 * within a group by display label (case-insensitive), so the inventory reads
 * busiest-first without implying any change to Hub truth.
 */
const STATE_RANK: Record<Exclude<WorkerFilter, "all">, number> = {
  approved: 0,
  pending: 1,
  offline: 2,
  revoked: 3,
};

export function sortWorkers(workers: readonly WorkerRecord[]): readonly WorkerRecord[] {
  return [...workers].sort((a, b) => {
    const rank = STATE_RANK[workerState(a)] - STATE_RANK[workerState(b)];
    if (rank !== 0) {
      return rank;
    }
    return workerLabel(a).toLowerCase().localeCompare(workerLabel(b).toLowerCase());
  });
}
