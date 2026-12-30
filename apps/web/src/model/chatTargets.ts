import type { SnapshotTaskSummary, SpaceMessage } from "../api/types";
import { isTaskTerminal } from "./taskState";

export const mentions = /(?<![\w.-])@(?:role:[a-z0-9](?:[a-z0-9._-]{0,57}[a-z0-9_-])?(?![\w-]|\.+[\w-])|task:[\w-]+|(?!role:|task:)[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?)(?![\w-]|\.[a-zA-Z0-9]|:+[\w-])/g;

function outsideFences(markdown: string) {
  let fence = "";
  return markdown.split("\n").map(line => {
    const content = line.replace(/^(?: {0,3}>[ \t]?)+/, "");
    if (fence) {
      const close = /^[ \t]*(`+|~+)[ \t]*\r?$/.exec(content);
      if (close?.[1].startsWith(fence)) fence = "";
      return "";
    }
    const open = /^ {0,3}(?:(?:[-+*]|\d{1,9}[.)])[ \t] {0,3})?(`{3,}(?!`)|~{3,})(.*)/.exec(content);
    if (!open || (open[1][0] === "`" && open[2].includes("`"))) return line;
    fence = open[1];
    return "";
  }).join("\n");
}

export function draftMentions(markdown: string) {
  const prose = outsideFences(markdown.trimStart());
  const query = /(?:^|\s)@([\w.:-]*)$/.exec(prose)?.[1] ?? null;
  const ends = new Map<number, number>();
  const stack: number[] = [];
  for (const match of prose.matchAll(/\\[\s\S]|[()\n]/g)) {
    if (match[0] === "(") stack.push(match.index);
    if (match[0] === ")" && stack.length) ends.set(stack.pop()!, match.index + 1);
    if (match[0] === "\n") stack.length = 0;
  }
  const names = new Set<string>();
  const syntax = /\\[!-/:-@[-`{-~]|`+|<[^<>\s]+>|\]\(|(?:https?:\/\/|mailto:)[^\s<>"']*/;
  const tokens = new RegExp(`${syntax.source}|${mentions.source}`, "g");
  let token;
  while ((token = tokens.exec(prose))) {
    const value = token[0];
    if (value.startsWith("@") && value !== "@task") names.add(value);
    if (value === "](") tokens.lastIndex = ends.get(token.index + 1) ?? tokens.lastIndex;
    if (value.startsWith("`")) {
      const runs = /`+/g;
      runs.lastIndex = tokens.lastIndex;
      let next;
      while ((next = runs.exec(prose))) {
        if (next[0] === value) { tokens.lastIndex = runs.lastIndex; break; }
      }
    }
  }
  return { names, query };
}

export interface ChatTaskIndex {
  readonly byId: ReadonlyMap<string, SnapshotTaskSummary>;
  readonly bySpaceHandle: ReadonlyMap<string, readonly SnapshotTaskSummary[]>;
}

export function indexChatTasks(
  tasks: readonly SnapshotTaskSummary[],
  byId?: ReadonlyMap<string, SnapshotTaskSummary>,
): ChatTaskIndex {
  const idMap = byId ?? new Map(tasks.map((t) => [t.id, t]));
  const bySpaceHandle = new Map<string, SnapshotTaskSummary[]>();
  for (const t of tasks) {
    if (!t.handle || isTaskTerminal(t)) continue;
    const key = `${t.spaceId}:${t.handle}`;
    const list = bySpaceHandle.get(key);
    if (list) list.push(t);
    else bySpaceHandle.set(key, [t]);
  }
  return { byId: idMap, bySpaceHandle };
}

/** Prefer the durable target from a receipt. Handles can be reused after settlement. */
export function targetTask(
  message: SpaceMessage,
  target: string,
  tasks: readonly SnapshotTaskSummary[],
  index?: ChatTaskIndex,
) {
  const delivery = message.deliveries.find(d => d.target === target);
  const prefix = `chat_${message.id}_`;
  const id = delivery?.requestId?.startsWith(prefix) ? delivery.requestId.slice(prefix.length)
    : target.startsWith("task:") ? target.slice(5) : null;
  if (index) {
    if (id) {
      const hit = index.byId.get(id);
      return hit && hit.spaceId === message.spaceId ? hit : undefined;
    }
    const candidates = index.bySpaceHandle.get(`${message.spaceId}:${target}`);
    return candidates?.find(t => t.createdAtMs <= message.createdAtMs);
  }
  return tasks.find(t => t.spaceId === message.spaceId && (id ? t.id === id :
    t.handle === target && !isTaskTerminal(t) && t.createdAtMs <= message.createdAtMs));
}

export function chatTaskName(task?: SnapshotTaskSummary) {
  if (task?.handle) return `@${task.handle}`;
  const title = task?.title.trim();
  return title ? title.length > 32 ? `${title.slice(0, 31)}…` : title : "Task";
}

export function chatTarget(
  message: SpaceMessage,
  target: string,
  tasks: readonly SnapshotTaskSummary[],
  index?: ChatTaskIndex,
) {
  const task = targetTask(message, target, tasks, index);
  return { task, label: target.startsWith("task:") ? chatTaskName(task) : `@${target}` };
}
