/**
 * Pure Task Tree projection for the List outline.
 *
 * Turns a flat Snapshot into deterministic, collapsible rows: parent/child
 * hierarchy, sibling order, filter matches with their ancestor chain, and the
 * ancestor-continuation flags the row renderer draws as tree stems. No React,
 * no formatting, no transport — `format.ts` stays a fact-wording module.
 */

import type { TaskRecord, TaskState, TaskStatus } from "../api/types";
import { isTaskActive, statusSetIncludes, taskComparator, type TaskPerspective, type TaskSort } from "./taskFilters";
import { indexTasks, taskParentId } from "./taskIndex";
import type { TaskTreeSource } from "./taskIndex";
import { taskStateOf } from "./taskState";

export interface TaskFilter {
  /** A multi-select status set; empty or absent means no status narrowing. */
  readonly statuses?: ReadonlySet<TaskStatus>;
  /** The Active perspective additionally excludes terminal states. */
  readonly perspective?: TaskPerspective;
}

/** One outline row; it carries the record's served `kind` and `status` pair. */
export type TreeRow = TreeRowFields & TaskState;

interface TreeRowFields {
  /** The underlying wire record (Snapshot summary or full Task record). */
  readonly task: TaskTreeSource;
  readonly id: string;
  readonly parentTaskId: string | null;
  readonly title: string;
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

function activeStatuses(filter: TaskFilter): ReadonlySet<TaskStatus> | null {
  return filter.statuses !== undefined && filter.statuses.size > 0
    ? filter.statuses
    : null;
}

/** Whether one Task satisfies the perspective and status narrowing. */
function sourceMatches(
  task: TaskTreeSource,
  statusSet: ReadonlySet<TaskStatus> | null,
  perspective: TaskPerspective,
): boolean {
  if (perspective === "active" && !isTaskActive(task)) {
    return false;
  }
  return statusSet === null || statusSetIncludes(statusSet, task);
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
  sort: TaskSort | null = null,
): TreeRow[] {
  const { byId, roots, childrenByParent } = indexTasks(tasks, taskComparator(sort));

  const statusSet = activeStatuses(filter);
  const perspective: TaskPerspective = filter.perspective ?? "all";
  const filterActive = statusSet !== null || perspective === "active";

  const matches = new Set<string>();
  if (filterActive) {
    for (const task of tasks) {
      if (!sourceMatches(task, statusSet, perspective)) {
        continue;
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
      ...taskStateOf(task),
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
