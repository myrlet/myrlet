import type { SnapshotTaskSummary } from "../api/types";
import { formatCompactDateTime } from "../format";
import { shortId } from "./shortId";
import { taskDisplayTitle } from "./taskDisplay";

export type TaskWorkContextKind = "blocked" | "parent" | "impact" | "duplicate";

export interface TaskWorkContext {
  readonly kind: TaskWorkContextKind;
  readonly text: string;
  readonly detail: string | null;
}

export function displayCancelReason(reason: string): string {
  return reason === "Attempt superseded by a later retry of the same Task"
    ? "Superseded by a later retry"
    : reason;
}

/**
 * One-line relationship context from snapshot facts only. Blocking wins over
 * parentage, parentage wins over downstream impact; ambiguous titles add a
 * stable identifier and recorded cancellation reason when available.
 */
export function buildTaskContextIndex(
  tasks: readonly SnapshotTaskSummary[],
  cancelReasonById: ReadonlyMap<string, string> = new Map(),
): ReadonlyMap<string, TaskWorkContext> {
  const byId = new Map(tasks.map((task) => [task.id, task] as const));
  const titleCounts = new Map<string, number>();
  const waitingOn = new Map<string, SnapshotTaskSummary[]>();
  for (const task of tasks) {
    const title = task.title.trim();
    if (title !== "") {
      titleCounts.set(title, (titleCounts.get(title) ?? 0) + 1);
    }
    for (const dependency of task.dependencies) {
      const entries = waitingOn.get(dependency) ?? [];
      entries.push(task);
      waitingOn.set(dependency, entries);
    }
  }

  const result = new Map<string, TaskWorkContext>();
  for (const task of tasks) {
    const blocker = task.blockedBy[0];
    const parent = task.parentTaskId === null ? null : byId.get(task.parentTaskId) ?? null;
    const dependent = (waitingOn.get(task.id) ?? []).find((entry) =>
      ["held", "queued", "dispatched"].includes(entry.status),
    );
    const ambiguous = (titleCounts.get(task.title.trim()) ?? 0) > 1;
    const rawCancelReason = cancelReasonById.get(task.id) ?? null;
    const cancelReason = rawCancelReason === null ? null : displayCancelReason(rawCancelReason);
    const disambiguator = ambiguous
      ? `${
          cancelReason === null ? "" : `${cancelReason} · `
        }${shortId(task.id)} · ${formatCompactDateTime(task.createdAtMs)}`
      : cancelReason;

    let kind: TaskWorkContextKind;
    let text: string;
    if (blocker !== undefined) {
      kind = "blocked";
      const blockerTask = byId.get(blocker.taskId);
      text = `Waiting → ${blockerTask === undefined ? shortId(blocker.taskId) : taskDisplayTitle(blockerTask)}`;
      if (task.blockedBy.length > 1) text += ` and ${task.blockedBy.length} more`;
    } else if (parent !== null) {
      kind = "parent";
      text = `Part of ${taskDisplayTitle(parent)}`;
    } else if (dependent !== undefined) {
      kind = "impact";
      text = `${taskDisplayTitle(dependent)} is waiting`;
    } else if (ambiguous) {
      kind = "duplicate";
      text = "Same-title Task";
    } else if (cancelReason !== null) {
      kind = "duplicate";
      text = cancelReason;
    } else {
      continue;
    }
    result.set(task.id, { kind, text, detail: disambiguator });
  }
  return result;
}
