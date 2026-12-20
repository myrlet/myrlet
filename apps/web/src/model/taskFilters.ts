/**
 * Workspace filter state: the perspective (All / Active) and the multi-select
 * status set.
 *
 * Pure functions only. The Hub stays the single source of Task facts; this
 * module decides which of those facts a view shows, never what they mean.
 *
 * Three honest perspectives:
 * - `active` narrows to the claimed execution states where a Worker holds the
 *   Task (`starting`, `running`, `idle`, `closing`) plus the waiting states
 *   (`held`, `queued`) and unfinished coordination groups (`pending`, `active`).
 * - `recent` (default) shows every unarchived Task (active, draft, and terminal
 *   Tasks not yet stamped Archived).
 * - `all` shows every loaded Task, including archived history.
 * The status set narrows within the perspective; an empty set means "no status
 * narrowing", never "nothing". Like the Hub's status filter, it selects
 * executions only.
 */

import type { CoordinationState, SnapshotTaskSummary, TaskState, TaskStatus } from "../api/types";
import { toggleIn } from "../shared/toggleIn";
import type { TaskTreeSource } from "./taskIndex";
import { executionStatusOf } from "./taskState";

/** States where an execution is still moving or waiting. Terminal states stay out. */
export const ACTIVE_STATUSES: readonly TaskStatus[] = [
  "held",
  "queued",
  "starting",
  "running",
  "idle",
  "closing",
];

/** Still moving or waiting: an Active execution status, or an unfinished group. */
export function isTaskActive(task: TaskState): boolean {
  return task.kind === "coordination" ? task.status !== "finished" : ACTIVE_STATUSES.includes(task.status);
}

/** Whether a status set admits a Task; a non-empty set never admits a group. */
export function statusSetIncludes(statuses: ReadonlySet<TaskStatus>, task: TaskState): boolean {
  const status = executionStatusOf(task);
  return status !== null && statuses.has(status);
}

export type TaskPerspective = "active" | "recent" | "all";

/** Attention order for sorting: what needs a decision first. */
const STATUS_RANK: Readonly<Record<TaskStatus, number>> = {
  draft: 0,
  held: 1,
  starting: 2,
  running: 3,
  idle: 4,
  closing: 5,
  queued: 6,
  cancelled: 7,
  finished: 8,
  failed: 9,
};

/** A group sorts beside the execution state that shares its attention level. */
const COORDINATION_RANK: Readonly<Record<CoordinationState, number>> = {
  pending: 1,
  active: 3,
  finished: 8,
};

function stateRank(task: TaskState): number {
  return task.kind === "coordination" ? COORDINATION_RANK[task.status] : STATUS_RANK[task.status];
}

export interface TaskFilterSelection {
  readonly perspective: TaskPerspective;
  /** Narrowing within the perspective; empty means all states. */
  readonly statuses: ReadonlySet<TaskStatus>;
}

/** Whether the Hub has stamped this Task Archived (`archivedAtMs` present). */
export function isTaskArchived(
  task: Pick<SnapshotTaskSummary, "archivedAtMs">,
): boolean {
  return task.archivedAtMs != null && Number.isFinite(task.archivedAtMs);
}

export const EMPTY_STATUSES: ReadonlySet<TaskStatus> = new Set<TaskStatus>();

export function toggleStatus(
  current: ReadonlySet<TaskStatus>,
  status: TaskStatus,
): ReadonlySet<TaskStatus> {
  return toggleIn(current, status);
}

/** Whether a perspective contains a Task (status + archive lifecycle). */
function perspectiveIncludes(
  perspective: TaskPerspective,
  task: TaskState & Pick<SnapshotTaskSummary, "archivedAtMs">,
): boolean {
  if (perspective === "active") {
    return isTaskActive(task);
  }
  if (perspective === "recent") {
    return !isTaskArchived(task);
  }
  return true;
}

/**
 * One Task's membership in the current selection. The perspective gates the
 * status set, so switching to `active` can never silently keep a terminal
 * status that the perspective excludes.
 */
export function matchesTaskFilters(
  task: SnapshotTaskSummary,
  selection: TaskFilterSelection,
): boolean {
  if (!perspectiveIncludes(selection.perspective, task)) {
    return false;
  }
  if (selection.statuses.size > 0 && !statusSetIncludes(selection.statuses, task)) {
    return false;
  }
  return true;
}

/** Every Task the selection admits, in input order. */
export function filterTasks(
  tasks: readonly SnapshotTaskSummary[],
  selection: TaskFilterSelection,
): SnapshotTaskSummary[] {
  return tasks.filter((task) => matchesTaskFilters(task, selection));
}

/**
 * List order is fixed: attention first (status), then newest update, then id.
 * There is no supported sort control; a future sort UI must define its own order.
 */
export function taskComparator(a: TaskTreeSource, b: TaskTreeSource): number {
  const primary = stateRank(a) - stateRank(b);
  if (primary !== 0) {
    return primary;
  }
  if (a.updatedAtMs !== b.updatedAtMs) {
    return b.updatedAtMs - a.updatedAtMs;
  }
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}
