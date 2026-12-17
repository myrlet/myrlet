import type { OsFamily, WorkerRecord } from "../api/types";
import type { TaskTreeSource } from "./taskIndex";
import { shortId } from "./shortId";
import { normalizeOsFamily } from "./workerInventory";
import { isWorkerOnline, isWorkerSchedulable, workerLabel } from "./workerPresence";

/**
 * A Worker can satisfy a hard capability requirement only while it is online,
 * approved, not revoked, reports every required name, and reports no unknown
 * name. A missing inventory satisfies nothing (zero facts are not a match).
 */
export function workerMeetsCapabilities(worker: WorkerRecord, required: readonly string[]): boolean {
  if (!isWorkerSchedulable(worker)) return false;
  const reported = worker.inventory?.capabilities ?? [];
  const unknown = worker.unknownCapabilities ?? [];
  return required.every((capability) => reported.includes(capability) && !unknown.includes(capability));
}

export function hasEligibleWorker(workers: readonly WorkerRecord[], required: readonly string[]): boolean {
  return required.length > 0 && workers.some((worker) => workerMeetsCapabilities(worker, required));
}

/**
 * True only when every eligible Worker reports a known capacity and none has a
 * free Slot. One unknown inventory means "unknown", never "full".
 */
export function allEligibleSlotsFull(workers: readonly WorkerRecord[]): boolean {
  if (workers.length === 0) return false;
  return workers.every((worker) => {
    const slots = worker.inventory?.slots;
    if (slots === undefined) return false;
    return slots === 0 || worker.activeTasks >= slots;
  });
}

/** Requirements must coexist on one eligible Worker, even if their union covers all names. */
export function matchCapabilities(workers: readonly WorkerRecord[], required: readonly string[]) {
  const eligible = workers.filter((worker) => workerMeetsCapabilities(worker, required));
  const missing = eligible.length
    ? []
    : required.filter((cap) => !workers.some((worker) => workerMeetsCapabilities(worker, [cap])));
  return { eligible, missing };
}

/** `none` is a coordination Task, which is never claimed and has no routing. */
export type TaskWorkerKind = "assigned" | "preferred" | "unclaimed" | "none";

export interface TaskWorkerPresentation {
  readonly kind: TaskWorkerKind;
  readonly workerId: string | null;
  readonly label: string;
  /** Display-only OS family of the assigned/preferred Worker record; `null` when unknown. */
  readonly osFamily: OsFamily | null;
  /** `null` when no Worker record is loaded; never optimistically `true`. */
  readonly online: boolean | null;
  readonly slotId: string | null;
  /** Tooltip: states the claim, presence, and Slot truthfully. */
  readonly title: string;
}

export function workerPresentation(
  task: TaskTreeSource,
  workerById: ReadonlyMap<string, WorkerRecord>,
  preferredWorkerId: string | null,
): TaskWorkerPresentation {
  const claimedWorkerId = task.claimedWorkerId;
  const slotId = task.slotId;

  if (task.kind === "coordination") {
    return {
      kind: "none",
      workerId: null,
      label: "",
      osFamily: null,
      online: null,
      slotId: null,
      title: "Coordination group; it is never claimed by a Worker",
    };
  }

  if (claimedWorkerId !== null) {
    const record = workerById.get(claimedWorkerId);
    const online = record === undefined ? null : isWorkerOnline(record);
    const label = record === undefined ? shortId(claimedWorkerId) : workerLabel(record);
    const osFamily = normalizeOsFamily(record?.inventory?.osFamily);
    const status = online === null ? "presence unknown" : online ? "online" : "offline";
    return {
      kind: "assigned",
      workerId: claimedWorkerId,
      label,
      osFamily,
      online,
      slotId,
      title: `Worker ${label} — ${status}${slotId === null ? "" : ` · ${slotId}`}`,
    };
  }

  if (preferredWorkerId !== null) {
    const record = workerById.get(preferredWorkerId);
    const online = record === undefined ? null : isWorkerOnline(record);
    const label = record === undefined ? shortId(preferredWorkerId) : workerLabel(record);
    const osFamily = normalizeOsFamily(record?.inventory?.osFamily);
    return {
      kind: "preferred",
      workerId: preferredWorkerId,
      label,
      osFamily,
      online,
      slotId: null,
      title: `Preferred Worker ${label} — not assigned`,
    };
  }

  return {
    kind: "unclaimed",
    workerId: null,
    label: "Unclaimed",
    osFamily: null,
    online: null,
    slotId,
    title:
      task.status === "draft"
        ? "Captured draft; trigger it to release it for execution"
        : "No Worker has claimed this Task",
  };
}

const slotCollator = new Intl.Collator("en", { numeric: true });

/** Numeric Slot order, tasks without a Slot last, `id` as the stable tie-break. */
export function compareSlotOrder(
  a: { readonly slotId: string | null; readonly id: string },
  b: { readonly slotId: string | null; readonly id: string },
): number {
  if ((a.slotId === null) !== (b.slotId === null)) return a.slotId === null ? 1 : -1;
  return slotCollator.compare(a.slotId ?? "", b.slotId ?? "") || a.id.localeCompare(b.id);
}
