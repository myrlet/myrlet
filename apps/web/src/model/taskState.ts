/**
 * Pure reads of a served Task status. A Task always has one of the ten Hub
 * lifecycle statuses; there is no derived group state.
 */

import type { TaskStatus } from "../api/types";

/**
 * The claimed statuses. A Worker holds the Task's claim and Slot in each:
 * `starting` before execution begins, `running` during a Round, `idle` between
 * Rounds, and `closing` while accepted work drains. They are not terminal and
 * never imply success.
 */
const CLAIMED_STATUSES: readonly TaskStatus[] = [
  "starting",
  "running",
  "idle",
  "closing",
];

/** Whether the Task is claimed; `draft`, `held`, `queued`, and terminals are not. */
function isClaimedStatus(status: TaskStatus): boolean {
  return CLAIMED_STATUSES.includes(status);
}

/** Whether a served status describes live execution that may still do work. */
export function isLiveState(task: { readonly status: TaskStatus }): boolean {
  return isClaimedStatus(task.status);
}

/**
 * Whether a Task still holds the Worker/Slot claim. A live Task holds it; a
 * terminal Task whose cancellation or finish is not yet safely confirmed keeps
 * a protected claim until the release stamp exists. Occupancy must follow this,
 * not the display status.
 */
export function holdsClaim(task: {
  readonly claimedWorkerId: string | null;
  readonly claimReleasedAtMs: number | null;
}): boolean {
  return task.claimedWorkerId !== null && task.claimReleasedAtMs === null;
}

/**
 * Whether the reported status describes live execution that may still do work.
 * `idle` is availability between Rounds, `closing` drains accepted work, and
 * `starting` may begin; none proves completion. Terminal states never do.
 */
export function isLiveStatus(status: TaskStatus): boolean {
  return isClaimedStatus(status);
}

/**
 * The Hub's terminal reading: a `finished`, `failed`, or `cancelled` Task.
 */
export function isTaskTerminal(task: { readonly status: TaskStatus }): boolean {
  return task.status === "finished" || task.status === "failed" || task.status === "cancelled";
}
