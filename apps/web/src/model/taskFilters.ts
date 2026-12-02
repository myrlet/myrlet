/**
 * Workspace filter state: the perspective (Active / All), the multi-select
 * status set, the inline query, and the List sort key.
 *
 * Pure functions only. The Hub stays the single source of Task facts; this
 * module decides which of those facts a view shows, never what they mean.
 *
 * Two honest perspectives:
 * - `active` is the operational default. It is the three states where work is
 *   still moving or waiting (`held`, `queued`, `dispatched`), so a fresh visit
 *   is not buried under terminal history.
 * - `all` is every loaded Task.
 * The status set narrows within the perspective; an empty set means "no status
 * narrowing", never "nothing".
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";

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
  held: 0,
  dispatched: 1,
  queued: 2,
  cancelled: 3,
  finished: 4,
};

export interface TaskFilterSelection {
  readonly perspective: TaskPerspective;
  /** Narrowing within the perspective; empty means all states. */
  readonly statuses: ReadonlySet<TaskStatus>;
  /** Case-insensitive substring over title, id, Workspace id, and Worker id. */
  readonly query: string;
}

export const EMPTY_STATUSES: ReadonlySet<TaskStatus> = new Set<TaskStatus>();

export function toggleStatus(
  current: ReadonlySet<TaskStatus>,
  status: TaskStatus,
): ReadonlySet<TaskStatus> {
  const next = new Set(current);
  if (next.has(status)) {
    next.delete(status);
  } else {
    next.add(status);
  }
  return next;
}

/** Whether a perspective contains a status at all. */
export function perspectiveIncludes(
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
  if (!perspectiveIncludes(selection.perspective, task.status)) {
    return false;
  }
  if (selection.statuses.size > 0 && !selection.statuses.has(task.status)) {
    return false;
  }
  const query = selection.query.trim().toLowerCase();
  if (query === "") {
    return true;
  }
  return [task.id, task.title, task.workspaceId, task.claimedWorkerId ?? ""].some((value) =>
    value.toLowerCase().includes(query),
  );
}

/** Every Task the selection admits, in input order. */
export function filterTasks(
  tasks: readonly SnapshotTaskSummary[],
  selection: TaskFilterSelection,
): SnapshotTaskSummary[] {
  return tasks.filter((task) => matchesTaskFilters(task, selection));
}

const progressKey = (task: SnapshotTaskSummary): number => {
  const summary = task.progressSummary;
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
export function sortTasks(
  tasks: readonly SnapshotTaskSummary[],
  sort: TaskSort | null,
): SnapshotTaskSummary[] {
  if (sort === null) {
    return [...tasks];
  }
  const direction = sort.direction === "asc" ? 1 : -1;
  const compare = (a: SnapshotTaskSummary, b: SnapshotTaskSummary): number => {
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
  return [...tasks].sort(compare);
}

/** Clicking the active column flips direction; a new column starts descending. */
export function nextSort(current: TaskSort | null, key: TaskSortKey): TaskSort {
  if (current !== null && current.key === key) {
    return { key, direction: current.direction === "desc" ? "asc" : "desc" };
  }
  return { key, direction: key === "status" ? "asc" : "desc" };
}
