/**
 * Board/List outline state for the authenticated workspace.
 *
 * Owns tree expansion (initialized from the first Snapshot and reinitialized
 * when the scope changes) and projects the filtered Task set into rows. The
 * filter itself lives in `useTaskFilters`; this hook only decides which
 * branches are open and which rows the List draws.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { TaskStatus } from "../api/types";
import type { TaskFilterSelection } from "../model/taskFilters";
import { buildTaskTreeRows } from "../model/taskTree";
import type { TaskFilter } from "../model/taskTree";
import type { TaskTreeSource } from "../model/taskIndex";

export function useWorkspaceOutline(
  tasks: readonly TaskTreeSource[],
  scopeKey: string | null,
  selection?: TaskFilterSelection,
  statusCounts?: Readonly<Record<TaskStatus, number>>,
) {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set<string>());
  const expandInitialized = useRef(false);
  const previousScopeKey = useRef(scopeKey);

  const parentIds = useMemo(() => {
    const parents = new Set<string>();
    for (const task of tasks) {
      const parent = "task" in task ? task.task.parentTaskId : task.parentTaskId;
      if (parent !== null) {
        parents.add(parent);
      }
    }
    return parents;
  }, [tasks]);

  // First load and scope changes: open every root Task that has children so the
  // new List is readable without clicking. Later snapshots within one scope
  // never override the operator's choices.
  useEffect(() => {
    if (previousScopeKey.current !== scopeKey) {
      previousScopeKey.current = scopeKey;
      expandInitialized.current = false;
      setExpanded(new Set());
    }
    if (expandInitialized.current || tasks.length === 0) {
      return;
    }
    expandInitialized.current = true;
    const next = new Set<string>();
    for (const task of tasks) {
      const parent = "task" in task ? task.task.parentTaskId : task.parentTaskId;
      if (parent === null && parentIds.has(task.id)) {
        next.add(task.id);
      }
    }
    if (next.size > 0) {
      setExpanded(next);
    }
  }, [parentIds, scopeKey, tasks]);

  const filter = useMemo<TaskFilter>(
    () =>
      selection === undefined
        ? {}
        : { statuses: selection.statuses, query: selection.query },
    [selection],
  );

  const rows = useMemo(
    () => buildTaskTreeRows(tasks, expanded, filter),
    [tasks, expanded, filter],
  );

  const allExpanded =
    parentIds.size > 0 && Array.from(parentIds).every((taskId) => expanded.has(taskId));

  const counts = useMemo<Record<TaskStatus, number>>(() => {
    if (statusCounts !== undefined) {
      return { ...statusCounts };
    }
    const next: Record<TaskStatus, number> = {
      held: 0,
      queued: 0,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    };
    for (const task of tasks) {
      next[task.status] = (next[task.status] ?? 0) + 1;
    }
    return next;
  }, [statusCounts, tasks]);

  const toggleExpand = useCallback((taskId: string) => {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(taskId)) {
        next.delete(taskId);
      } else {
        next.add(taskId);
      }
      return next;
    });
  }, []);

  const toggleExpandAll = useCallback(() => {
    setExpanded((current) => {
      const everyOpen =
        parentIds.size > 0 && Array.from(parentIds).every((taskId) => current.has(taskId));
      return everyOpen ? new Set<string>() : new Set(parentIds);
    });
  }, [parentIds]);

  return {
    rows,
    allExpanded,
    statusCounts: counts,
    toggleExpand,
    toggleExpandAll,
    hasTreeRows: parentIds.size > 0,
  };
}
