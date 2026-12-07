/**
 * Space scope for the authenticated workspace.
 *
 * Owns the current scope, derives its loaded Task list and counts, and falls
 * back to `general` or the first Space when the current one disappears.
 * `ALL_TASKS` is a real scope — every loaded Task — while the first frame still
 * lands on one concrete Space so the Board never opens on the whole atlas by
 * surprise.
 */

import { useCallback, useEffect, useMemo, useState } from "react";

import type { SnapshotTaskSummary, Space } from "../api/types";
import {
  ALL_TASKS,
  buildTaskSpaceModel,
  defaultTaskSpace,
  scopeTasksToSpace,
} from "../model/taskSpaces";

export function useTaskSpaces(
  tasks: readonly SnapshotTaskSummary[],
  catalog: readonly Space[] | null,
) {
  const { spaces, spaceIdByTaskId, nameBySpaceId } = useMemo(
    () => buildTaskSpaceModel(tasks, catalog ?? []),
    [catalog, tasks],
  );
  const fallbackSpace = useMemo(() => defaultTaskSpace(spaces), [spaces]);
  /* The spatial canvas opens on the whole loaded set; a Space is a narrowing the
     operator chooses, never a silent default. */
  const [selectedSpace, setSelectedSpace] = useState<string | null>(ALL_TASKS);

  useEffect(() => {
    setSelectedSpace((current) => {
      if (
        current !== null &&
        (current === ALL_TASKS || spaces.some((space) => space.id === current))
      ) {
        return current;
      }
      return fallbackSpace;
    });
  }, [fallbackSpace, spaces]);

  const currentSpace =
    selectedSpace !== null &&
    (selectedSpace === ALL_TASKS || spaces.some((space) => space.id === selectedSpace))
      ? selectedSpace
      : fallbackSpace;

  const scopedTasks = useMemo(
    () => scopeTasksToSpace(tasks, spaceIdByTaskId, currentSpace),
    [currentSpace, tasks, spaceIdByTaskId],
  );

  const setSpace = useCallback((space: string) => {
    setSelectedSpace(space);
  }, []);

  return {
    spaces,
    spaceIdByTaskId,
    nameBySpaceId,
    currentSpace,
    setSpace,
    scopedTasks,
  };
}
