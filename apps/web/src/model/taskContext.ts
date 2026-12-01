import type { SnapshotTaskSummary } from "../api/types";
import { shortId } from "./shortId";

export type TaskWorkContextKind = "blocked" | "parent" | "impact" | "duplicate";

export interface TaskWorkContext {
  readonly kind: TaskWorkContextKind;
  readonly text: string;
  readonly detail: string | null;
}

export function displayCancelReason(reason: string): string {
  return reason === "Attempt superseded by a later retry of the same Task"
    ? "被后续重试取代"
    : reason;
}

function formatTaskTime(ms: number): string {
  const date = new Date(ms);
  const now = new Date();
  if (Number.isNaN(date.getTime())) return "时间未知";
  const time = `${String(date.getHours()).padStart(2, "0")}:${String(
    date.getMinutes(),
  ).padStart(2, "0")}`;
  if (
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  ) {
    return time;
  }
  const day = `${String(date.getMonth() + 1).padStart(2, "0")}-${String(
    date.getDate(),
  ).padStart(2, "0")} ${time}`;
  return date.getFullYear() === now.getFullYear() ? day : `${date.getFullYear()}-${day}`;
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
        }${shortId(task.id)} · ${formatTaskTime(task.createdAtMs)}`
      : cancelReason;

    let kind: TaskWorkContextKind;
    let text: string;
    if (blocker !== undefined) {
      kind = "blocked";
      text = `等待 → ${byId.get(blocker.taskId)?.title ?? shortId(blocker.taskId)}`;
      if (task.blockedBy.length > 1) text += ` 等 ${task.blockedBy.length} 条`;
    } else if (parent !== null) {
      kind = "parent";
      text = `属于 ${parent.title || shortId(parent.id)}`;
    } else if (dependent !== undefined) {
      kind = "impact";
      text = `${dependent.title || shortId(dependent.id)} 正在等待`;
    } else if (ambiguous) {
      kind = "duplicate";
      text = "同名任务";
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
