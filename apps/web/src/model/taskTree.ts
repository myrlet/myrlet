/**
 * Pure Task Tree projection for the List outline.
 *
 * Turns a flat Snapshot into deterministic, collapsible rows: parent/child
 * hierarchy, sibling order, filter matches with their ancestor chain, and the
 * ancestor-continuation flags the row renderer draws as tree stems. No React,
 * no formatting, no transport — `format.ts` stays a fact-wording module.
 */

import type { ExecutorKind, TaskRecord, TaskStatus } from "../api/types";
import { indexTasks, taskParentId } from "./taskIndex";
import type { TaskTreeSource } from "./taskIndex";

export interface TaskFilter {
  /** Free-text match against id, title, Workspace id, and the claimed worker id. */
  readonly query?: string;
  /** One exact status (legacy single-select). */
  readonly status?: TaskStatus | "all" | null;
  /** A multi-select status set; empty or absent means no status narrowing. */
  readonly statuses?: ReadonlySet<TaskStatus>;
  readonly workerId?: string | "all" | null;
  readonly executorKind?: ExecutorKind | "all" | null;
}

export interface TreeRow {
  /** The underlying wire record (Snapshot summary or full Task record). */
  readonly task: TaskTreeSource;
  readonly id: string;
  readonly parentTaskId: string | null;
  readonly title: string;
  readonly status: TaskStatus;
  /** 0-based visual depth inside the rendered tree (Root = 0). */
  readonly depth: number;
  /** Whether the loaded data contains at least one child of this Task. */
  readonly hasChildren: boolean;
  /** Number of loaded child Tasks. */
  readonly childCount: number;
  /** Whether this row's children are currently rendered. */
  readonly expanded: boolean;
  /** Whether this row itself satisfies the active filter (false when inactive). */
  readonly matchesFilter: boolean;
  /** Whether this row is the last visible child of its direct parent. */
  readonly isLastSibling: boolean;
  /** For each ancestor depth (0..depth-1), whether a vertical stem continues past this row. */
  readonly ancestorContinuations: readonly boolean[];
  /** Number of declared sibling dependencies. */
  readonly dependencyCount: number;
  /** Whether this Task carries a sourceTaskId (copy/retry provenance). */
  readonly hasSourceTask: boolean;
}

function isTaskRecord(task: TaskTreeSource): task is TaskRecord {
  return "task" in task && typeof (task as TaskRecord).task === "object";
}

/** Task title regardless of whether the source is a summary or record. */
export function taskTitle(task: TaskTreeSource): string {
  return isTaskRecord(task) ? task.task.title : task.title;
}

function activeStatus(filter: TaskFilter): TaskStatus | null {
  const value = filter.status;
  return value && value !== "all" ? value : null;
}

function activeString(value: string | "all" | null | undefined): string | null {
  return value && value !== "all" ? value : null;
}

/**
 * Build deterministic collapsible tree rows from a flat Task list.
 *
 * - Preserves parent/child hierarchy up to the five-level Task Tree.
 * - Sibling order is `createdAtMs`, then lexical `id` (stable across renders).
 * - When a filter is active, a Task is shown if it matches *or* a descendant
 *   matches; ancestors of a match are kept visible and auto-expanded so the
 *   matched Task never loses its tree context.
 * - `expanded` controls which branches render when no filter is active.
 */
export function buildTaskTreeRows(
  tasks: readonly TaskTreeSource[],
  expanded: ReadonlySet<string>,
  filter: TaskFilter = {},
): TreeRow[] {
  const { byId, roots, childrenByParent } = indexTasks(tasks);

  const query = (filter.query ?? "").trim().toLowerCase();
  const statusFilter = activeStatus(filter);
  const statusSet = filter.statuses !== undefined && filter.statuses.size > 0
    ? filter.statuses
    : null;
  const workerFilter = activeString(filter.workerId);
  const executorFilter = activeString(filter.executorKind);
  const filterActive =
    query !== "" ||
    statusFilter !== null ||
    statusSet !== null ||
    workerFilter !== null ||
    executorFilter !== null;

  const matches = new Set<string>();
  if (filterActive) {
    for (const task of tasks) {
      if (statusFilter !== null && task.status !== statusFilter) {
        continue;
      }
      if (statusSet !== null && !statusSet.has(task.status)) {
        continue;
      }
      if (workerFilter !== null && task.claimedWorkerId !== workerFilter) {
        continue;
      }
      if (executorFilter !== null && task.executorKind !== executorFilter) {
        continue;
      }
      if (query !== "") {
        const haystack = [
          task.id,
          taskTitle(task),
          isTaskRecord(task) ? task.task.workspaceId : task.workspaceId,
          task.claimedWorkerId ?? "",
        ];
        if (!haystack.some((value) => value.toLowerCase().includes(query))) {
          continue;
        }
      }
      matches.add(task.id);
    }
  }

  // Matched Tasks plus their ancestor chain, so tree context is never broken.
  const included = new Set<string>();
  const autoExpanded = new Set<string>();
  if (filterActive) {
    for (const id of matches) {
      let current: TaskTreeSource | undefined = byId.get(id);
      while (current && !included.has(current.id)) {
        included.add(current.id);
        const parentId = taskParentId(current);
        if (parentId === null) {
          break;
        }
        const parent = byId.get(parentId);
        if (!parent || parent.id === current.id) {
          break;
        }
        autoExpanded.add(parent.id);
        current = parent;
      }
    }
  }

  const rows: TreeRow[] = [];
  const visited = new Set<string>();

  const visit = (
    task: TaskTreeSource,
    depth: number,
    isLastSibling: boolean,
    ancestorContinuations: readonly boolean[],
  ): void => {
    if (visited.has(task.id)) {
      return;
    }
    visited.add(task.id);

    if (filterActive && !included.has(task.id)) {
      return;
    }

    const allChildren = childrenByParent.get(task.id) ?? [];
    const visibleChildren = filterActive
      ? allChildren.filter((child) => included.has(child.id))
      : allChildren;
    const isOpen = allChildren.length > 0 && (autoExpanded.has(task.id) || expanded.has(task.id));
    const dependencyCount = isTaskRecord(task)
      ? task.task.dependencies.length
      : task.dependencies.length;
    const hasSourceTask =
      (isTaskRecord(task) ? task.task.sourceTaskId : task.sourceTaskId) !== null;

    rows.push({
      task,
      id: task.id,
      parentTaskId: taskParentId(task),
      title: taskTitle(task),
      status: task.status,
      depth,
      hasChildren: allChildren.length > 0,
      childCount: allChildren.length,
      expanded: isOpen,
      matchesFilter: filterActive && matches.has(task.id),
      isLastSibling,
      ancestorContinuations,
      dependencyCount,
      hasSourceTask,
    });

    if (isOpen) {
      const childContinuations = depth === 0 ? [] : [...ancestorContinuations, !isLastSibling];
      visibleChildren.forEach((child, index) => {
        visit(child, depth + 1, index === visibleChildren.length - 1, childContinuations);
      });
    }
  };

  const visibleRoots = filterActive ? roots.filter((root) => included.has(root.id)) : roots;
  visibleRoots.forEach((root, index) => {
    visit(root, 0, index === visibleRoots.length - 1, []);
  });

  return rows;
}
