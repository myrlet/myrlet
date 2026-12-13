/**
 * Partition scoped Tasks between the infinite 2D Topology Canvas and the
 * collapsible bottom Standalone History Ledger.
 *
 * Canvas keeps:
 * - Every active, blocked, queued, claimed, or draft Task (`starting`, `running`,
 *   `idle`, `closing`, `held`, `queued`, `draft`)
 * - Every terminal Task (`finished`, `cancelled`) that belongs to a connected
 *   non-archived Topology Island (parent/child, dependency, or source edge to any Task in scope).
 *
 * - Every unfinished coordination group (`pending`, `active`); a finished group
 *   follows the terminal rule.
 *
 * Standalone History Ledger holds:
 * - Archived and isolated terminal Tasks (all terminal Tasks in By Worker) (`finished`, `cancelled`) with no graph edges,
 *   sorted newest-first so the infinite canvas stays spacious and focused on
 *   live work and topology structure.
 */

import { visitTaskSources } from "./topologyGraph";
import { isTaskArchived } from "./taskFilters";
import { isTaskTerminal } from "./taskState";
import type { SnapshotTaskSummary } from "../api/types";

export interface TopologyPartition {
  /** Tasks rendered on the infinite 2D Topology canvas. */
  readonly canvasTasks: SnapshotTaskSummary[];
  /** Standalone finished executions and groups for the bottom History Ledger (newest first). */
  readonly standaloneFinished: SnapshotTaskSummary[];
  /** Standalone cancelled Tasks for the nested Cancelled ledger section (newest first). */
  readonly standaloneCancelled: SnapshotTaskSummary[];
}

function newestFirst(a: SnapshotTaskSummary, b: SnapshotTaskSummary): number {
  return b.updatedAtMs - a.updatedAtMs || b.createdAtMs - a.createdAtMs || a.id.localeCompare(b.id);
}

/** Partition a Task set into Topology canvas tasks vs. standalone history rows. */
export function partitionTopologyTasks(
  tasks: readonly SnapshotTaskSummary[],
  layout: "topology" | "workers" = "topology",
): TopologyPartition {
  if (tasks.length === 0) {
    return { canvasTasks: [], standaloneFinished: [], standaloneCancelled: [] };
  }

  const eligible = layout === "topology" ? tasks.filter((task) => !isTaskArchived(task)) : [];
  const byId = new Set(eligible.map((task) => task.id));
  const connectedIds = new Set<string>();

  for (const task of eligible) {
    visitTaskSources(task, (from, to) => {
      if (byId.has(from)) {
        connectedIds.add(from);
        connectedIds.add(to);
      }
    });
  }

  const canvasTasks: SnapshotTaskSummary[] = [];
  const standaloneFinished: SnapshotTaskSummary[] = [];
  const standaloneCancelled: SnapshotTaskSummary[] = [];

  for (const task of tasks) {
    if (!isTaskTerminal(task) || connectedIds.has(task.id)) {
      canvasTasks.push(task);
    } else if (task.kind === "execution" && task.status === "cancelled") {
      standaloneCancelled.push(task);
    } else {
      standaloneFinished.push(task);
    }
  }

  standaloneFinished.sort(newestFirst);
  standaloneCancelled.sort(newestFirst);

  return { canvasTasks, standaloneFinished, standaloneCancelled };
}
