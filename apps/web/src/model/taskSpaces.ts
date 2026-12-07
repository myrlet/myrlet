/**
 * Space projection for the current Space scope.
 *
 * A Task references one logical Space through `spaceId`. The Hub catalog
 * supplies display names and includes Spaces with no loaded Task; counts are
 * derived only from the Tasks currently loaded.
 */

import type { SnapshotTaskSummary, Space } from "../api/types";

export interface TaskSpaceSummary {
  readonly id: string;
  readonly name: string;
  readonly taskCount: number;
}

export interface TaskSpaceModel {
  readonly spaces: readonly TaskSpaceSummary[];
  /** Every loaded Task's referenced Space id. */
  readonly spaceIdByTaskId: ReadonlyMap<string, string>;
  /** Display name per Space id, including ids seen only on Tasks. */
  readonly nameBySpaceId: ReadonlyMap<string, string>;
}

const compareText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** Resolve the catalog plus the Spaces actually referenced by loaded Tasks. */
export function buildTaskSpaceModel(
  tasks: readonly SnapshotTaskSummary[],
  catalog: readonly Space[],
): TaskSpaceModel {
  const nameBySpaceId = new Map<string, string>();
  for (const space of catalog) {
    nameBySpaceId.set(space.id, space.name);
  }

  const spaceIdByTaskId = new Map<string, string>();
  const taskCountBySpace = new Map<string, number>();
  for (const task of tasks) {
    spaceIdByTaskId.set(task.id, task.spaceId);
    if (!nameBySpaceId.has(task.spaceId)) {
      nameBySpaceId.set(task.spaceId, task.spaceId);
    }
    taskCountBySpace.set(task.spaceId, (taskCountBySpace.get(task.spaceId) ?? 0) + 1);
  }

  const ids = new Set<string>([...nameBySpaceId.keys(), ...taskCountBySpace.keys()]);
  const spaces = [...ids]
    .map((id) => ({
      id,
      name: nameBySpaceId.get(id) ?? id,
      taskCount: taskCountBySpace.get(id) ?? 0,
    }))
    .sort((a, b) => compareText(a.id, b.id));

  return { spaces, spaceIdByTaskId, nameBySpaceId };
}

/**
 * `general` is the stable home Space, otherwise the first id wins. `null`
 * there means the catalog and the Snapshot hold no Space at all; it never
 * means "All Tasks".
 */
export function defaultTaskSpace(spaces: readonly TaskSpaceSummary[]): string | null {
  return spaces.find((space) => space.id === "general")?.id ?? spaces[0]?.id ?? null;
}

/**
 * Scope value for every loaded Task. Space ids are non-empty on the wire, so
 * the empty string is reserved for "All Tasks" and can never collide with a
 * real Space.
 */
export const ALL_TASKS = "";

export function scopeTasksToSpace(
  tasks: readonly SnapshotTaskSummary[],
  spaceIdByTaskId: ReadonlyMap<string, string>,
  spaceId: string | null,
): SnapshotTaskSummary[] {
  if (spaceId === ALL_TASKS) {
    return [...tasks];
  }
  if (spaceId === null) {
    return [];
  }
  return tasks.filter((task) => spaceIdByTaskId.get(task.id) === spaceId);
}
