/**
 * Pure reads of the served `kind` and `status` pair. Every rule branches on
 * `kind` before `status`, because `finished` exists in both vocabularies. The
 * Hub derives a coordination state from all children, including ones outside a
 * truncated Snapshot, so nothing here recomputes it from loaded children.
 */

import type { TaskState, TaskStatus } from "../api/types";

/** The pair alone, copied from any projection without losing its correlation. */
export function taskStateOf(task: TaskState): TaskState {
  return task.kind === "coordination"
    ? { kind: "coordination", status: task.status }
    : { kind: "execution", status: task.status };
}

/** The execution lifecycle status, or `null` for a coordination Task. */
export function executionStatusOf(task: TaskState): TaskStatus | null {
  return task.kind === "execution" ? task.status : null;
}

/**
 * The claimed execution states. A Worker holds the Task's claim and Slot in
 * each: `starting` before execution begins, `running` during a Round, `idle`
 * between Rounds, and `closing` while accepted work drains. They are not
 * terminal and never imply success.
 */
export const CLAIMED_STATUSES: readonly TaskStatus[] = [
  "starting",
  "running",
  "idle",
  "closing",
];

/** Whether the Task is claimed; `draft`, `held`, `queued`, and terminals are not. */
export function isClaimedStatus(status: TaskStatus): boolean {
  return CLAIMED_STATUSES.includes(status);
}

/**
 * Asked of a served `kind` and `status` pair. A coordination group never holds
 * a claim, so only an execution state can be claimed.
 */
export function isClaimedState(task: TaskState): boolean {
  return task.kind === "execution" && isClaimedStatus(task.status);
}

/** Whether a served pair describes live execution that may still do work. */
export function isLiveState(task: TaskState): boolean {
  return isClaimedState(task);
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
 * Whether the reported state describes live execution that may still do work.
 * `idle` is availability between Rounds, `closing` drains accepted work, and
 * `starting` may begin; none proves completion. Terminal states never do.
 */
export function isLiveStatus(status: TaskStatus): boolean {
  return isClaimedStatus(status);
}

/** Whether two projections carry the same served pair. */
export function sameTaskState(a: TaskState, b: TaskState): boolean {
  return a.kind === b.kind && a.status === b.status;
}

/**
 * The Hub's terminal reading: a `finished`, `failed`, or `cancelled` execution,
 * or a coordination Task that currently displays `finished`. A group can leave
 * `finished` again when a new unfinished child appears.
 */
export function isTaskTerminal(task: TaskState): boolean {
  return task.kind === "coordination"
    ? task.status === "finished"
    : task.status === "finished" || task.status === "failed" || task.status === "cancelled";
}
