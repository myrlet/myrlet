/**
 * Pure Space Chat derivations: sender labels, delivery classification,
 * participant and handoff summaries, message filtering and loaded-message search.
 */

import type { SnapshotTaskSummary, SpaceMessage, WorkerRecord } from "../../api/types";
import { chatHeader } from "../../model/chatHeader";
import { chatTarget, chatTaskName, mentions } from "../../model/chatTargets";
import { isTaskTerminal } from "../../model/taskState";
import { workerLabel } from "../../model/workerPresence";

export type ChatFilter = "All" | "Handoffs" | "Selected task";

export interface ChatDeliveryView {
  readonly target: string;
  readonly outcome: SpaceMessage["deliveries"][number]["outcome"];
  readonly requestId?: string | null;
  readonly task?: SnapshotTaskSummary;
  readonly label: string;
}

export interface ChatRow {
  readonly msg: SpaceMessage;
  readonly task: SnapshotTaskSummary | undefined;
  readonly deliveries: readonly ChatDeliveryView[];
  readonly senderLabel: string;
  readonly header: ReturnType<typeof chatHeader>;
}

export interface ChatRoute {
  readonly from: string;
  readonly to: string;
  readonly id: string;
  readonly pr?: string;
  readonly status?: string;
}

/** Resolve a message's sender name from its kind and loaded records. */
function chatSenderLabel(
  msg: Pick<SpaceMessage, "senderKind" | "senderWorkerId">,
  task: SnapshotTaskSummary | undefined,
  workerById: ReadonlyMap<string, WorkerRecord>,
): string {
  if (msg.senderKind === "admin") return "Admin";
  if (msg.senderKind === "owner") {
    const worker = msg.senderWorkerId ? workerById.get(msg.senderWorkerId) : undefined;
    return worker ? `Owner · ${workerLabel(worker)}` : "Owner";
  }
  return chatTaskName(task);
}

/** Decorate every loaded message with resolved Task, deliveries, sender and header facts. */
export function buildChatRows(
  messages: readonly SpaceMessage[],
  taskById: ReadonlyMap<string, SnapshotTaskSummary>,
  tasks: readonly SnapshotTaskSummary[],
  workerById: ReadonlyMap<string, WorkerRecord>,
): ChatRow[] {
  return messages.map((msg) => {
    const task = msg.taskId ? taskById.get(msg.taskId) : undefined;
    const deliveries = msg.deliveries.map((delivery) => ({
      ...delivery,
      ...chatTarget(msg, delivery.target, tasks),
    }));
    return {
      msg,
      task,
      deliveries,
      senderLabel: chatSenderLabel(msg, task, workerById),
      header: chatHeader(msg.markdown),
    };
  });
}

/** Most frequent senders, bounded to the six participant options. */
export function chatParticipants(messages: readonly ChatRow[]): string[] {
  const counts = new Map<string, number>();
  for (const message of messages) counts.set(message.senderLabel, (counts.get(message.senderLabel) ?? 0) + 1);
  return [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 6).map(([name]) => name);
}

/** The three most recent handoffs to a still-live Task, newest first. */
export function recentChatRoutes(messages: readonly ChatRow[]): Map<string, ChatRoute> {
  const routes = new Map<string, ChatRoute>();
  for (let index = messages.length - 1; index >= 0 && routes.size < 3; index--) {
    const { task, deliveries, header } = messages[index];
    if (!task) continue;
    for (const delivery of deliveries) {
      if (routes.size === 3) break;
      if (delivery.outcome !== "appended" || !delivery.task || isTaskTerminal(delivery.task)) continue;
      const key = `${task.id}/${delivery.task.id}`;
      if (!routes.has(key)) {
        routes.set(key, {
          from: chatTaskName(task),
          to: delivery.label,
          id: delivery.task.id,
          pr: header.pr,
          status: delivery.task.status,
        });
      }
    }
  }
  return routes;
}

export function filterChatRows(
  messages: readonly ChatRow[],
  filter: ChatFilter,
  selectedTaskId: string | null,
  participant: string | null,
): ChatRow[] {
  return messages.filter(({ task, deliveries, header, senderLabel }) => {
    const okFilter = filter === "All" || (filter === "Handoffs"
      ? header.status || deliveries.some((delivery) => delivery.outcome === "appended")
      : !!selectedTaskId && (task?.id === selectedTaskId || deliveries.some((delivery) => delivery.task?.id === selectedTaskId)));
    const okParticipant = !participant || senderLabel === participant;
    return okFilter && okParticipant;
  });
}

/**
 * Match loaded messages by a PR or issue number without matching longer numbers,
 * otherwise by case-insensitive Markdown text.
 */
export function searchChatHits(visible: readonly ChatRow[], term: string | undefined): ChatRow[] {
  if (!term) return [];
  // A bare GitHub URL is rendered as PR #123. Never match #1234 for #123.
  const number = /^(?:pr\s*#?|#)(\d+)$/.exec(term)?.[1];
  const pr = number && new RegExp(`(?:/pull/|#|pr\\s+)${number}(?!\\d)`, "i");
  return visible.filter(({ msg }) => pr ? pr.test(msg.markdown) : msg.markdown.toLowerCase().includes(term));
}

/** The trailing `@mention` token being typed, or `null`. */
export function mentionQueryOf(draft: string): string | null {
  const match = /(?:^|\s)@([a-zA-Z0-9._:-]*)$/.exec(draft);
  return match ? match[1] : null;
}

/** Live Task targets with handles matching the mention query, bounded to six. */
export function mentionCandidatesOf(
  targets: readonly SnapshotTaskSummary[],
  query: string | null,
  dismissed: boolean,
): (SnapshotTaskSummary & { readonly handle: string })[] {
  if (query === null || dismissed) return [];
  const prefix = query.toLowerCase();
  return targets
    .filter((task): task is SnapshotTaskSummary & { readonly handle: string } => Boolean(task.handle))
    .filter((task) => task.handle.toLowerCase().startsWith(prefix))
    .slice(0, 6);
}

/** Non-terminal Tasks in the current Space that can be woken by a mention. */
export function mentionableTargets(
  tasks: readonly SnapshotTaskSummary[],
  spaceId: string | undefined,
): SnapshotTaskSummary[] {
  return tasks.filter((task) => task.spaceId === spaceId && !isTaskTerminal(task));
}

/** Replace the trailing mention token with the chosen handle. */
export function applyMentionToDraft(draft: string, handle: string): string {
  return draft.replace(/(^|\s)@[a-zA-Z0-9._:-]*$/, `$1@${handle} `);
}

/** Append a handle mention to the current draft and keep a separating space. */
export function appendMentionToDraft(draft: string, handle: string): string {
  return `${draft.trimEnd()}${draft.trim() ? " " : ""}@${handle} `;
}

/** Composer mention guard: `@all`, then the five-target bound. */
export function mentionGuard(draft: string): string {
  const names = new Set(draft.match(mentions));
  return names.has("@all") ? "@all is disabled. Mention specific Tasks." : names.size > 5 ? "Mention at most 5 targets." : "";
}

/** Sender and recipient names for the composer's mention count line. */
export function mentionCountText(draft: string): string {
  const count = new Set(draft.match(mentions)).size;
  return count ? `${count}/5 mentions · May wake Tasks` : "Admin · ⌘/Ctrl Enter";
}

/** Decision status wording for an Inbox-linked message. */
export function decisionLabel(msg: Pick<SpaceMessage, "decision" | "answer" | "withdrawnAtMs">): string {
  if (!msg.decision) return "In Inbox";
  if (msg.answer) return "Decision answered";
  if (msg.withdrawnAtMs) return "Decision withdrawn";
  return "Review decision";
}

/** Strip one leading recipient mention when the message was addressed to the destination Task. */
export function messageProse(
  body: string,
  recipient: ChatDeliveryView | undefined,
  destination: SnapshotTaskSummary | undefined,
): string {
  return destination && recipient && body.startsWith(`@${recipient.target} `)
    ? body.slice(recipient.target.length + 2)
    : body;
}

/** The single delivery addressed to the only recipient, if exactly one exists. */
export function soleRecipient(deliveries: readonly ChatDeliveryView[]): ChatDeliveryView | undefined {
  return deliveries.length === 1 ? deliveries[0] : undefined;
}

/** Deliveries still worth listing on a message row (excludes the Inbox marker and inline handoff). */
export function visibleDeliveries(
  deliveries: readonly ChatDeliveryView[],
  msgInInbox: boolean,
  destination: SnapshotTaskSummary | undefined,
  recipient: ChatDeliveryView | undefined,
): ChatDeliveryView[] {
  return deliveries.filter((delivery) =>
    (delivery.outcome !== "inbox" || !msgInInbox) &&
    (!destination || delivery !== recipient || delivery.outcome !== "appended"));
}

/** Local calendar day key for grouping adjacent messages under day separators. */
export function messageDayKey(createdAtMs: number): string {
  return new Date(createdAtMs).toDateString();
}

/** Short day heading for a divider before `createdAtMs`. */
export function dayDividerLabel(createdAtMs: number): string {
  return new Date(createdAtMs).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

