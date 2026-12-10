/**
 * Workspace filter state: the perspective (All / Active), the multi-select
 * status set, and the List sort key.
 *
 * Pure functions only. The Hub stays the single source of Task facts; this
 * module decides which of those facts a view shows, never what they mean.
 *
 * Two honest perspectives:
 * - `all` is the default: every loaded Task, including terminal history.
 * - `active` narrows to the three states where work is still moving or waiting
 *   (`held`, `queued`, `dispatched`).
 * The status set narrows within the perspective; an empty set means "no status
 * narrowing", never "nothing".
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { compareTasks, taskProgressSummary } from "./taskIndex";
import type { TaskTreeSource } from "./taskIndex";

/** States where a Task is still moving or waiting. Terminal states stay out. */
export const ACTIVE_STATUSES: readonly TaskStatus[] = ["held", "queued", "dispatched"];

export type TaskPerspective = "active" | "all";

export type TaskSortKey = "status" | "progress" | "updated";

export type TaskSortDirection = "asc" | "desc";

export interface TaskSort {
  readonly key: TaskSortKey;
  readonly direction: TaskSortDirection;
}

/** Attention order for sorting: what needs a decision first. */
const STATUS_RANK: Readonly<Record<TaskStatus, number>> = {
  draft: 0,
  held: 1,
  dispatched: 2,
  queued: 3,
  cancelled: 4,
  finished: 5,
};

export interface TaskFilterSelection {
  readonly perspective: TaskPerspective;
  /** Narrowing within the perspective; empty means all states. */
  readonly statuses: ReadonlySet<TaskStatus>;
  /**
   * Whether terminal Tasks stamped with `archivedAtMs` are included.
   * Defaults to `true` when omitted so callers that do not pass it keep
   * existing behavior.
   */
  readonly showArchived?: boolean;
}

/** Whether the Hub has stamped this Task Archived (`archivedAtMs` present). */
export function isTaskArchived(
  task: Pick<SnapshotTaskSummary, "archivedAtMs">,
): boolean {
  return task.archivedAtMs != null && Number.isFinite(task.archivedAtMs);
}

export const EMPTY_STATUSES: ReadonlySet<TaskStatus> = new Set<TaskStatus>();

/** Add or remove one value without mutating the caller's set. */
export function toggleIn<T>(current: ReadonlySet<T>, value: T): ReadonlySet<T> {
  const next = new Set(current);
  if (next.has(value)) {
    next.delete(value);
  } else {
    next.add(value);
  }
  return next;
}

export function toggleStatus(
  current: ReadonlySet<TaskStatus>,
  status: TaskStatus,
): ReadonlySet<TaskStatus> {
  return toggleIn(current, status);
}

/** Whether a perspective contains a status at all. */
function perspectiveIncludes(
  perspective: TaskPerspective,
  status: TaskStatus,
): boolean {
  return perspective === "all" || ACTIVE_STATUSES.includes(status);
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
  if (selection.showArchived === false && isTaskArchived(task)) {
    return false;
  }
  if (!perspectiveIncludes(selection.perspective, task.status)) {
    return false;
  }
  if (selection.statuses.size > 0 && !selection.statuses.has(task.status)) {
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

const progressKey = (task: TaskTreeSource): number => {
  const summary = taskProgressSummary(task);
  if (summary === null || summary.totalSteps === 0) {
    return -1;
  }
  return summary.resolvedSteps / summary.totalSteps;
};

/**
 * Sorting is presentation only. `status` puts a Task that needs a decision
 * first, `progress` compares resolved ratio, and `updated` compares the last
 * Hub write. Ties fall back to `updatedAtMs`, then id, so the order is stable.
 */
export function taskComparator(sort: TaskSort | null) {
  if (sort === null) return compareTasks;
  const direction = sort.direction === "asc" ? 1 : -1;
  return (a: TaskTreeSource, b: TaskTreeSource): number => {
    let primary = 0;
    switch (sort.key) {
      case "status":
        primary = STATUS_RANK[a.status] - STATUS_RANK[b.status];
        break;
      case "progress":
        primary = progressKey(a) - progressKey(b);
        break;
      case "updated":
        primary = a.updatedAtMs - b.updatedAtMs;
        break;
    }
    if (primary !== 0) {
      return primary * direction;
    }
    if (a.updatedAtMs !== b.updatedAtMs) {
      return b.updatedAtMs - a.updatedAtMs;
    }
    return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
  };
}

/** Clicking the active column flips direction; a new column starts descending. */
export function nextSort(current: TaskSort | null, key: TaskSortKey): TaskSort {
  if (current !== null && current.key === key) {
    return { key, direction: current.direction === "desc" ? "asc" : "desc" };
  }
  return { key, direction: key === "status" ? "asc" : "desc" };
}
