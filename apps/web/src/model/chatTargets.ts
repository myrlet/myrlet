import type { SnapshotTaskSummary, SpaceMessage } from "../api/types";
import { isTaskTerminal } from "./taskState";

export const mentions = /(?<![\w.-])@(?:task:[a-zA-Z0-9_-]+|[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?)(?![\w-]|\.[a-zA-Z0-9])/g;

/** Prefer the durable target from a receipt. Handles can be reused after settlement. */
export function targetTask(message: SpaceMessage, target: string, tasks: readonly SnapshotTaskSummary[]) {
  const delivery = message.deliveries.find(d => d.target === target);
  const prefix = `chat_${message.id}_`;
  const id = delivery?.requestId?.startsWith(prefix) ? delivery.requestId.slice(prefix.length)
    : target.startsWith("task:") ? target.slice(5) : null;
  return tasks.find(t => t.spaceId === message.spaceId && (id ? t.id === id :
    t.handle === target && !isTaskTerminal(t) && t.createdAtMs <= message.createdAtMs));
}

export function chatTaskName(task?: SnapshotTaskSummary) {
  if (task?.handle) return `@${task.handle}`;
  const title = task?.title.trim();
  return title ? title.length > 32 ? `${title.slice(0, 31)}…` : title : "Task";
}

export function chatTarget(message: SpaceMessage, target: string, tasks: readonly SnapshotTaskSummary[]) {
  const task = targetTask(message, target, tasks);
  return { task, label: target.startsWith("task:") ? chatTaskName(task) : `@${target}` };
}
