/**
 * Task-category projection for the current workspace scope.
 *
 * A Task Tree shares one category: the category stored on the Root Task whose
 * id is the tree's `rootTaskId`. Snapshot summaries also carry a per-Task
 * category, but that field must not split a tree across category scopes.
 */

import type { SnapshotTaskSummary } from "../api/types";

export interface TaskCategorySummary {
  readonly name: string;
  readonly taskCount: number;
}

export interface TaskCategoryModel {
  readonly categories: readonly TaskCategorySummary[];
  readonly effectiveCategoryByTaskId: ReadonlyMap<string, string>;
}

const compareText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** Resolve every Task through its visible Root Task, with an own-category fallback. */
export function buildTaskCategoryModel(
  tasks: readonly SnapshotTaskSummary[],
): TaskCategoryModel {
  const rootCategoryById = new Map<string, string>();
  for (const task of tasks) {
    if (task.id === task.rootTaskId) {
      rootCategoryById.set(task.rootTaskId, task.category);
    }
  }

  const effectiveCategoryByTaskId = new Map<string, string>();
  const taskCountByCategory = new Map<string, number>();
  for (const task of tasks) {
    const category = rootCategoryById.get(task.rootTaskId) ?? task.category;
    effectiveCategoryByTaskId.set(task.id, category);
    taskCountByCategory.set(category, (taskCountByCategory.get(category) ?? 0) + 1);
  }

  const categories = [...taskCountByCategory.entries()]
    .map(([name, taskCount]) => ({ name, taskCount }))
    .sort((a, b) => compareText(a.name, b.name));

  return { categories, effectiveCategoryByTaskId };
}

/**
 * `general` is the stable home category, otherwise the first name wins. `null`
 * there means the Snapshot holds no Task at all; it never means "All Tasks".
 */
export function defaultTaskCategory(
  categories: readonly TaskCategorySummary[],
): string | null {
  return (
    categories.find((category) => category.name === "general")?.name ??
    categories[0]?.name ??
    null
  );
}

/**
 * Scope value for every loaded Task. Category names are non-empty on the wire,
 * so the empty string is reserved for "All Tasks" and can never collide with a
 * real category.
 */
export const ALL_TASKS = "";

export function scopeTasksToCategory(
  tasks: readonly SnapshotTaskSummary[],
  effectiveCategoryByTaskId: ReadonlyMap<string, string>,
  category: string | null,
): SnapshotTaskSummary[] {
  if (category === ALL_TASKS) {
    return [...tasks];
  }
  if (category === null) {
    return [];
  }
  return tasks.filter((task) => effectiveCategoryByTaskId.get(task.id) === category);
}
