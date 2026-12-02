/**
 * Workspace projection for the current workspace scope.
 *
 * A Task references one logical Workspace through `workspaceId`. The Hub catalog
 * supplies display names and includes Workspaces with no loaded Task; counts are
 * derived only from the Tasks currently loaded.
 */

import type { SnapshotTaskSummary, Workspace } from "../api/types";

export interface TaskWorkspaceSummary {
  readonly id: string;
  readonly name: string;
  readonly taskCount: number;
}

export interface TaskWorkspaceModel {
  readonly workspaces: readonly TaskWorkspaceSummary[];
  /** Every loaded Task's referenced Workspace id. */
  readonly workspaceIdByTaskId: ReadonlyMap<string, string>;
  /** Display name per Workspace id, including ids seen only on Tasks. */
  readonly nameByWorkspaceId: ReadonlyMap<string, string>;
}

const compareText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** Resolve the catalog plus the Workspaces actually referenced by loaded Tasks. */
export function buildTaskWorkspaceModel(
  tasks: readonly SnapshotTaskSummary[],
  catalog: readonly Workspace[],
): TaskWorkspaceModel {
  const nameByWorkspaceId = new Map<string, string>();
  for (const workspace of catalog) {
    nameByWorkspaceId.set(workspace.id, workspace.name);
  }

  const workspaceIdByTaskId = new Map<string, string>();
  const taskCountByWorkspace = new Map<string, number>();
  for (const task of tasks) {
    workspaceIdByTaskId.set(task.id, task.workspaceId);
    if (!nameByWorkspaceId.has(task.workspaceId)) {
      nameByWorkspaceId.set(task.workspaceId, task.workspaceId);
    }
    taskCountByWorkspace.set(
      task.workspaceId,
      (taskCountByWorkspace.get(task.workspaceId) ?? 0) + 1,
    );
  }

  const ids = new Set<string>([...nameByWorkspaceId.keys(), ...taskCountByWorkspace.keys()]);
  const workspaces = [...ids]
    .map((id) => ({
      id,
      name: nameByWorkspaceId.get(id) ?? id,
      taskCount: taskCountByWorkspace.get(id) ?? 0,
    }))
    .sort((a, b) => compareText(a.id, b.id));

  return { workspaces, workspaceIdByTaskId, nameByWorkspaceId };
}

/**
 * `general` is the stable home Workspace, otherwise the first id wins. `null`
 * there means the catalog and the Snapshot hold no Workspace at all; it never
 * means "All Tasks".
 */
export function defaultTaskWorkspace(
  workspaces: readonly TaskWorkspaceSummary[],
): string | null {
  return (
    workspaces.find((workspace) => workspace.id === "general")?.id ??
    workspaces[0]?.id ??
    null
  );
}

/**
 * Scope value for every loaded Task. Workspace ids are non-empty on the wire,
 * so the empty string is reserved for "All Tasks" and can never collide with a
 * real Workspace.
 */
export const ALL_TASKS = "";

export function scopeTasksToWorkspace(
  tasks: readonly SnapshotTaskSummary[],
  workspaceIdByTaskId: ReadonlyMap<string, string>,
  workspaceId: string | null,
): SnapshotTaskSummary[] {
  if (workspaceId === ALL_TASKS) {
    return [...tasks];
  }
  if (workspaceId === null) {
    return [];
  }
  return tasks.filter((task) => workspaceIdByTaskId.get(task.id) === workspaceId);
}
