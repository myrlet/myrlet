import type { SnapshotTaskSummary, TaskStatus, WorkerRecord } from "../api/types";
import { isTaskArchived } from "./taskFilters";
import { compareSlotOrder, workerPresentation } from "./taskRouting";
import { holdsClaim } from "./taskState";
import type { ListGroup } from "./workspaceMode";

const statusOrder: readonly TaskStatus[] = [
  "running", "starting", "closing", "idle", "held", "queued", "draft", "failed", "finished", "cancelled",
];

/** Group by Snapshot facts only. Late card/tag reads must never relocate a row. */
export function groupedTasks(tasks: readonly SnapshotTaskSummary[], group: ListGroup, workers: ReadonlyMap<string, WorkerRecord>) {
  const buckets = new Map<string | null, SnapshotTaskSummary[]>();
  for (const task of tasks) {
    if (isTaskArchived(task)) continue;
    const key = group === "worker" ? task.claimedWorkerId : group === "role" ? task.role ?? null : task.status;
    const bucket = buckets.get(key);
    if (bucket) bucket.push(task);
    else buckets.set(key, [task]);
  }
  const groups = Array.from(buckets, ([key, rows]) => {
    const first = rows[0];
    const label = group === "worker" ? workerPresentation(first, workers, null).label : key ?? "No role";
    if (group === "worker" && key) {
      rows.sort((a, b) => Number(holdsClaim(b)) - Number(holdsClaim(a)) || compareSlotOrder(a, b));
    }
    return { key, label, rows };
  });
  groups.sort((a, b) => group === "status"
    ? statusOrder.indexOf(a.rows[0].status) - statusOrder.indexOf(b.rows[0].status)
    : Number(a.key === null) - Number(b.key === null) || a.label.localeCompare(b.label) || (a.key ?? "").localeCompare(b.key ?? ""));
  return { groups, order: groups.flatMap(({ rows }) => rows.map(t => t.id)) };
}
