/**
 * Workspace scope for the authenticated workspace.
 *
 * Owns the current scope, derives its loaded Task list and counts, and falls
 * back to `general` or the first Workspace when the current one disappears.
 * `ALL_TASKS` is a real scope — every loaded Task — while the first frame still
 * lands on one concrete Workspace so the Board never opens on the whole atlas by
 * surprise.
 */

import { useCallback, useEffect, useMemo, useState } from "react";

import type { SnapshotTaskSummary, Workspace } from "../api/types";
import {
  ALL_TASKS,
  buildTaskWorkspaceModel,
  defaultTaskWorkspace,
  scopeTasksToWorkspace,
} from "../model/taskWorkspaces";

export function useTaskWorkspaces(
  tasks: readonly SnapshotTaskSummary[],
  catalog: readonly Workspace[] | null,
) {
  const { workspaces, workspaceIdByTaskId, nameByWorkspaceId } = useMemo(
    () => buildTaskWorkspaceModel(tasks, catalog ?? []),
    [catalog, tasks],
  );
  const fallbackWorkspace = useMemo(
    () => defaultTaskWorkspace(workspaces),
    [workspaces],
  );
  /* The spatial canvas opens on the whole loaded set; a Workspace is a
     narrowing the operator chooses, never a silent default. */
  const [selectedWorkspace, setSelectedWorkspace] = useState<string | null>(ALL_TASKS);

  useEffect(() => {
    setSelectedWorkspace((current) => {
      if (
        current !== null &&
        (current === ALL_TASKS || workspaces.some((workspace) => workspace.id === current))
      ) {
        return current;
      }
      return fallbackWorkspace;
    });
  }, [fallbackWorkspace, workspaces]);

  const currentWorkspace =
    selectedWorkspace !== null &&
    (selectedWorkspace === ALL_TASKS ||
      workspaces.some((workspace) => workspace.id === selectedWorkspace))
      ? selectedWorkspace
      : fallbackWorkspace;

  const scopedTasks = useMemo(
    () => scopeTasksToWorkspace(tasks, workspaceIdByTaskId, currentWorkspace),
    [currentWorkspace, tasks, workspaceIdByTaskId],
  );

  const setWorkspace = useCallback((workspace: string) => {
    setSelectedWorkspace(workspace);
  }, []);

  return {
    workspaces,
    workspaceIdByTaskId,
    nameByWorkspaceId,
    currentWorkspace,
    setWorkspace,
    scopedTasks,
  };
}
