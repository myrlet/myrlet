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

/** Whether two projections carry the same served pair. */
export function sameTaskState(a: TaskState, b: TaskState): boolean {
  return a.kind === b.kind && a.status === b.status;
}

/**
 * The Hub's terminal reading: a `finished` or `cancelled` execution, or a
 * coordination Task that currently displays `finished`. A group can leave
 * `finished` again when a new unfinished child appears.
 */
export function isTaskTerminal(task: TaskState): boolean {
  return task.kind === "coordination"
    ? task.status === "finished"
    : task.status === "finished" || task.status === "cancelled";
}
