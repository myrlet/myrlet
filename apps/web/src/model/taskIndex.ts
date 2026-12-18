import type { RoundStats, SnapshotTaskSummary, TaskRecord, TaskStatus } from "../api/types";

export type TaskTreeSource = SnapshotTaskSummary | TaskRecord;

export function taskParentId(task: TaskTreeSource): string | null {
  return "task" in task ? task.task.parentTaskId : task.parentTaskId;
}

/**
 * The derived Round statistics every Task read carries. A list row built from a
 * full record and a row built from a Snapshot summary both read the same fields,
 * so a projection never invents counts from steps.
 */
export function taskRoundStats(task: TaskTreeSource): RoundStats {
  return task.rounds;
}

export function compareTasks(a: TaskTreeSource, b: TaskTreeSource): number {
  if (a.createdAtMs !== b.createdAtMs) return a.createdAtMs - b.createdAtMs;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/** Index the available records. Each consumer decides how to traverse or lay them out. */
export function indexTasks<T extends TaskTreeSource>(tasks: readonly T[], compare: (a: T, b: T) => number = compareTasks) {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const roots: T[] = [];
  const childrenByParent = new Map<string, T[]>();
  for (const task of tasks) {
    const parent = taskParentId(task);
    if (parent === null || parent === task.id || !byId.has(parent)) {
      roots.push(task);
      continue;
    }
    const children = childrenByParent.get(parent);
    if (children) children.push(task);
    else childrenByParent.set(parent, [task]);
  }
  roots.sort(compare);
  for (const children of childrenByParent.values()) children.sort(compare);
  return { byId, childrenByParent, roots };
}

/** Per-status execution counts, like the Hub's status totals; groups are not counted. */
export const countStatuses = (
  tasks: readonly SnapshotTaskSummary[],
): Record<TaskStatus, number> => {
  const counts: Record<TaskStatus, number> = {
    draft: 0,
    held: 0,
    queued: 0,
    starting: 0,
    running: 0,
    idle: 0,
    closing: 0,
    finished: 0,
    failed: 0,
    cancelled: 0,
  };
  for (const task of tasks) {
    if (task.kind === "execution") counts[task.status] += 1;
  }
  return counts;
};
