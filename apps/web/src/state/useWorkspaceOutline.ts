/**
 * Board/List outline state for the authenticated workspace.
 *
 * Pure derived expansion model: root Tasks with children start expanded on the
 * first render without a post-mount useEffect jump. Explicit operator toggles
 * are stored as per-scope overrides.
 */

import { useCallback, useMemo, useState } from "react";

import type { TaskFilterSelection } from "../model/taskFilters";
import { buildTaskTreeRows } from "../model/taskTree";
import type { TaskFilter } from "../model/taskTree";
import { taskParentId } from "../model/taskIndex";
import type { TaskTreeSource } from "../model/taskIndex";

interface OutlineOverrides {
  readonly scopeKey: string | null;
  readonly entries: ReadonlyMap<string, boolean>;
}

export function useWorkspaceOutline(
  tasks: readonly TaskTreeSource[],
  scopeKey: string | null,
  selection?: TaskFilterSelection,
) {
  const [overrides, setOverrides] = useState<OutlineOverrides>(() => ({
    scopeKey,
    entries: new Map(),
  }));

  const { parentIds, defaultExpandedIds } = useMemo(() => {
    const parents = new Set<string>();
    for (const task of tasks) {
      const parent = taskParentId(task);
      if (parent !== null) parents.add(parent);
    }
    const roots = new Set<string>();
    for (const task of tasks) {
      if (taskParentId(task) === null && parents.has(task.id)) {
        roots.add(task.id);
      }
    }
    return { parentIds: parents, defaultExpandedIds: roots };
  }, [tasks]);

  const activeOverrides = overrides.scopeKey === scopeKey ? overrides.entries : null;

  const expanded = useMemo(() => {
    const next = new Set<string>(defaultExpandedIds);
    if (activeOverrides) {
      for (const [id, open] of activeOverrides) {
        if (open) next.add(id);
        else next.delete(id);
      }
    }
    return next;
  }, [defaultExpandedIds, activeOverrides]);

  const filter = useMemo<TaskFilter>(
    () =>
      selection === undefined
        ? {}
        : { statuses: selection.statuses, perspective: selection.perspective },
    [selection],
  );

  const rows = useMemo(
    () => buildTaskTreeRows(tasks, expanded, filter),
    [tasks, expanded, filter],
  );

  const allExpanded =
    parentIds.size > 0 && Array.from(parentIds).every((taskId) => expanded.has(taskId));

  // Search the same scope and filters without changing the expanded branches.
  const getSearchRows = useCallback(
    () => buildTaskTreeRows(tasks, parentIds, filter),
    [tasks, parentIds, filter],
  );

  const toggleExpand = useCallback(
    (taskId: string) => {
      setOverrides((current) => {
        const base = current.scopeKey === scopeKey ? current.entries : new Map<string, boolean>();
        const wasOpen = base.has(taskId) ? base.get(taskId)! : defaultExpandedIds.has(taskId);
        const next = new Map(base);
        next.set(taskId, !wasOpen);
        return { scopeKey, entries: next };
      });
    },
    [scopeKey, defaultExpandedIds],
  );

  const toggleExpandAll = useCallback(() => {
    setOverrides((current) => {
      const base = current.scopeKey === scopeKey ? current.entries : new Map<string, boolean>();
      const everyOpen =
        parentIds.size > 0 &&
        Array.from(parentIds).every((id) => (base.has(id) ? base.get(id)! : defaultExpandedIds.has(id)));
      const next = new Map<string, boolean>();
      for (const id of parentIds) {
        next.set(id, !everyOpen);
      }
      return { scopeKey, entries: next };
    });
  }, [scopeKey, parentIds, defaultExpandedIds]);

  return {
    rows,
    getSearchRows: allExpanded || !parentIds.size ? undefined : getSearchRows,
    allExpanded,
    toggleExpand,
    toggleExpandAll,
    hasTreeRows: parentIds.size > 0,
  };
}
