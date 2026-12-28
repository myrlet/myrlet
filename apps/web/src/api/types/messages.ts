import type { SpaceId, TaskId, WorkerId } from "./ids";

/** One immutable suggested choice on a decision request. */
interface InboxChoice {
  id: string;
  label: string;
}

/** Explicit decision-request payload. Presence defines a decision request; absence is a notice. */
interface InboxDecision {
  choices: InboxChoice[];
}

type InboxResponder =
  | { kind: "admin" }
  | { kind: "worker"; workerId: WorkerId };

type ControlOutcome = "accepted" | "rejected" | "unsupported" | "unavailable" | "uncertain";

interface TaskControlReply {
  taskId: TaskId;
  requestId: string;
  operation: "append" | "interrupt" | "close";
  outcome: ControlOutcome;
  reason?: string | null;
  roundNumber?: number | null;
  startsRound: boolean;
}

interface InboxAnswer {
  choiceId?: string | null;
  text?: string | null;
  answeredBy: InboxResponder;
  answeredAtMs: number;
  appendResult: TaskControlReply;
}

export type AnswerInboxRequest =
  | { choiceId: string; text?: undefined }
  | { text: string; choiceId?: undefined };

/** Shared operator Inbox. Reading a message does not change the shared marker. */
export interface InboxMessage {
  id: string;
  senderWorkerId: WorkerId;
  taskId: TaskId;
  markdown: string;
  createdAtMs: number;
  readAtMs: number | null;
  decision?: InboxDecision | null;
  answer?: InboxAnswer | null;
  withdrawnAtMs?: number | null;
}

export interface InboxPage {
  messages: InboxMessage[];
  nextCursor: string | null;
}

export interface InboxTaskSummary {
  taskId: TaskId;
  pendingDecisionCount: number;
  unreadNoticeCount: number;
}

export interface InboxSummaryPage {
  tasks: InboxTaskSummary[];
  nextCursor: string | null;
}

type MessageSenderKind = "task" | "owner" | "admin";
type MessageVisibility = "space" | "inbox_only";
type ChatDeliveryOutcome = "appended" | "skipped_finished" | "attention" | "inbox" | "rate_limited" | "rejected";

interface ChatDelivery {
  target: string;
  outcome: ChatDeliveryOutcome;
  requestId?: string | null;
}

/** Space Chat message row (`visibility === "space"`) from the unified `messages` table. */
export interface SpaceMessage {
  id: string;
  spaceId: SpaceId;
  senderKind: MessageSenderKind;
  senderWorkerId?: WorkerId | null;
  taskId?: TaskId | null;
  markdown: string;
  createdAtMs: number;
  decision?: InboxDecision | null;
  answer?: InboxAnswer | null;
  withdrawnAtMs?: number | null;
  mentions: string[];
  deliveries: ChatDelivery[];
  inInbox: boolean;
  visibility: MessageVisibility;
}

export interface SpaceMessagesPage {
  messages: SpaceMessage[];
  nextCursor: string | null;
}

export interface PostSpaceMessageRequest {
  markdown: string;
}
