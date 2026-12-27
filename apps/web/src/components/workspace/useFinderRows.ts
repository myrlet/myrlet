import { useMemo } from "react";
import type { WorkerRecord } from "../../api/types";
import { taskStateMeta } from "../../format";
import { selectTaskPresentation } from "../../model/taskPresentation";
import type { TreeRow } from "../../model/taskTree";
import { workerLabel } from "../../model/workerPresence";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { harnessName } from "../workers/WorkerInventory";

export function useFinderRows(
  query: string,
  workers: readonly WorkerRecord[],
  rows: readonly TreeRow[],
  filterActive: boolean,
  getSearchRows?: () => readonly TreeRow[],
) {
  const workerById = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const facts = useTaskCardFacts();
  const trimmed = query.trim().toLowerCase();
  const searching = trimmed.length > 0;
  const searchRows = useMemo(
    () => searching && getSearchRows ? getSearchRows() : rows,
    [searching, getSearchRows, rows],
  );
  const visibleRows = useMemo(() => {
    // Ancestors contextualize the tree, but never become search matches
    // themselves when the active status or perspective excludes them.
    if (!trimmed) return searchRows;
    return searchRows.filter((row) => {
      if (filterActive && !row.matchesFilter) return false;
      const worker = row.task.claimedWorkerId ? workerById.get(row.task.claimedWorkerId) : undefined;
      const executor = row.task.executorKind;
      const cached = facts.factsById.get(row.id);
      const handle = "task" in row.task ? row.task.task.handle : row.task.handle ??
        (cached && cached.updatedAtMs >= row.task.updatedAtMs ? cached.handle : null);
      if (handle && `@${handle}`.toLowerCase().includes(trimmed)) return true;
      return [row.title, row.id, taskStateMeta(row.status).label, worker ? workerLabel(worker) : "", executor && harnessName(executor)]
        .join(" ").toLowerCase().includes(trimmed);
    });
  }, [filterActive, searchRows, trimmed, workerById, facts.factsById]);
  const matches = filterActive ? visibleRows.filter(row => row.matchesFilter).length : visibleRows.length;
  // Project the filtered order once, including searches. Keyboard moves only change selection.
  const models = useMemo(() => {
    const context = { ...facts, workerById };
    return visibleRows.map(row => selectTaskPresentation(row.task, context));
  }, [visibleRows, facts, workerById]);
  const hasPr = !searching && models.some(model => model.links.some(link => link.kind === "github_pr"));
  return { trimmed, visibleRows, models, hasPr, matches };
}
