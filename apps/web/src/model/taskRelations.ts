import type { ProgressSummary, TaskState } from "../api/types";
import { taskDisplayTitle } from "./taskDisplay";
import { taskParentId, type TaskTreeSource } from "./taskIndex";
import { progressSummaryOf } from "./taskProgress";
import { shortId } from "./shortId";
import { taskStateOf } from "./taskState";

/** One Task as it appears in a relationship list, with its served state pair. */
export type TaskGraphRow = {
  readonly progressSummary?: ProgressSummary | null;
  readonly id: string;
  readonly title: string;
} & TaskState;

/**
 * Bidirectional index over the loaded Snapshot (plus any bounded tree rows).
 * A related Task outside the loaded set is simply absent from `byId`; callers
 * still keep its real id and state that the read was bounded.
 */
export interface TaskRelationIndex {
  readonly byId: ReadonlyMap<string, TaskGraphRow>;
  readonly childrenByParent: ReadonlyMap<string, readonly TaskGraphRow[]>;
  /** Downstream: Tasks whose declared dependencies include this id. */
  readonly dependedOnBy: ReadonlyMap<string, readonly TaskGraphRow[]>;
  /** Upstream: declared dependencies, in record order. */
  readonly dependenciesById: ReadonlyMap<string, readonly string[]>;
  readonly parentOf: ReadonlyMap<string, string | null>;
  readonly sourceOf: ReadonlyMap<string, string | null>;
  /** Tasks whose `sourceTaskId` is this id. */
  readonly sourcedBy: ReadonlyMap<string, readonly TaskGraphRow[]>;
}

export function sourceTitle(task: TaskTreeSource): string {
  return taskDisplayTitle("task" in task ? { id: task.id, title: task.task.title } : task);
}

function sourceDependencies(task: TaskTreeSource): readonly string[] {
  return "task" in task ? task.task.dependencies : task.dependencies;
}

function sourceSourceTaskId(task: TaskTreeSource): string | null {
  return "task" in task ? task.task.sourceTaskId : task.sourceTaskId;
}

function rowFor(task: TaskTreeSource): TaskGraphRow {
  return { id: task.id, title: sourceTitle(task), ...taskStateOf(task), progressSummary: progressSummaryOf(task) };
}

/**
 * Index the loaded Task set both ways. `relatedRows` are bounded one-hop rows
 * that carry no parent or dependency fields; they only fill in display titles.
 */
export function buildTaskRelationIndex(
  tasks: readonly TaskTreeSource[],
  relatedRows: readonly ({ readonly id: string; readonly title: string } & TaskState)[] = [],
): TaskRelationIndex {
  const byId = new Map<string, TaskGraphRow>();
  const childrenByParent = new Map<string, TaskGraphRow[]>();
  const dependedOnBy = new Map<string, TaskGraphRow[]>();
  const dependenciesById = new Map<string, readonly string[]>();
  const parentOf = new Map<string, string | null>();
  const sourceOf = new Map<string, string | null>();
  const sourcedBy = new Map<string, TaskGraphRow[]>();

  const addRow = (row: TaskGraphRow): TaskGraphRow => {
    const existing = byId.get(row.id);
    if (existing !== undefined) {
      return existing;
    }
    byId.set(row.id, row);
    return row;
  };

  for (const task of tasks) {
    const row = addRow(rowFor(task));
    const parentId = taskParentId(task);
    parentOf.set(task.id, parentId);
    if (parentId !== null && parentId !== task.id) {
      const siblings = childrenByParent.get(parentId) ?? [];
      siblings.push(row);
      childrenByParent.set(parentId, siblings);
    }
    const dependencies = sourceDependencies(task);
    dependenciesById.set(task.id, dependencies);
    for (const dependencyId of dependencies) {
      const dependents = dependedOnBy.get(dependencyId) ?? [];
      dependents.push(row);
      dependedOnBy.set(dependencyId, dependents);
    }
    const sourceId = sourceSourceTaskId(task);
    sourceOf.set(task.id, sourceId);
    if (sourceId !== null && sourceId !== task.id) {
      const retries = sourcedBy.get(sourceId) ?? [];
      retries.push(row);
      sourcedBy.set(sourceId, retries);
    }
  }

  for (const related of relatedRows) {
    addRow({ id: related.id, title: taskDisplayTitle(related), ...taskStateOf(related) });
  }

  return { byId, childrenByParent, dependedOnBy, dependenciesById, parentOf, sourceOf, sourcedBy };
}

/**
 * The selected Task plus every Task it is directly related to in either
 * direction: parent, children, upstream dependencies, downstream dependents,
 * and source/retry provenance. Selection focus is a one-hop fact, never a
 * transitive graph walk.
 */
export function relatedTaskIds(index: TaskRelationIndex, selectedTaskId: string | null): ReadonlySet<string> {
  if (selectedTaskId === null) return new Set();
  const related = new Set<string>([selectedTaskId]);
  const addRows = (rows: readonly TaskGraphRow[] | undefined): void => {
    for (const row of rows ?? []) related.add(row.id);
  };
  const parentId = index.parentOf.get(selectedTaskId) ?? null;
  if (parentId !== null) related.add(parentId);
  for (const dependencyId of index.dependenciesById.get(selectedTaskId) ?? []) {
    related.add(dependencyId);
  }
  const sourceId = index.sourceOf.get(selectedTaskId) ?? null;
  if (sourceId !== null) related.add(sourceId);
  addRows(index.childrenByParent.get(selectedTaskId));
  addRows(index.dependedOnBy.get(selectedTaskId));
  addRows(index.sourcedBy.get(selectedTaskId));
  return related;
}

/** Dependencies only ever name executions, so a blocking status is an execution state. */
export function upstreamTasksOf(task: TaskTreeSource, graph?: TaskRelationIndex): TaskGraphRow[] {
  const blockers = new Map(task.blockedBy.map((row) => [row.taskId, row.status]));
  return [...new Set([...blockers.keys(), ...sourceDependencies(task)])]
    .map((id): TaskGraphRow | null => {
      const row = graph?.byId.get(id);
      const blocked = blockers.get(id);
      const state: TaskState | null =
        blocked !== undefined ? { kind: "execution", status: blocked } : row ? taskStateOf(row) : null;
      return state
        ? { id, title: row?.title ?? shortId(id), ...state, progressSummary: row?.progressSummary }
        : null;
    })
    .filter((row) => row !== null);
}
