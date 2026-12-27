import type { HubClientOptions } from "./client";
import { json } from "./transport";
import type {
  AnswerInboxRequest,
  InboxMessage,
  InboxPage,
  InboxSummaryPage,
  PostSpaceMessageRequest,
  SpaceMessage,
  SpaceMessagesPage,
} from "./types";

export const messages = {
  listInbox(cursor: string | null, signal?: AbortSignal, limit?: number): Promise<InboxPage> {
    return json(this.baseUrl, "GET", "/v1/inbox", { query: { cursor, limit }, signal });
  },

  getInboxMessage(id: string, signal?: AbortSignal): Promise<InboxMessage> {
    return json(this.baseUrl, "GET", `/v1/inbox/${encodeURIComponent(id)}`, { signal });
  },

  getInboxSummary(cursor: string | null = null, signal?: AbortSignal, limit?: number): Promise<InboxSummaryPage> {
    return json(this.baseUrl, "GET", "/v1/inbox/summary", { query: { cursor, limit }, signal });
  },

  setInboxRead(id: string, read: boolean, idempotencyKey: string, signal?: AbortSignal): Promise<InboxMessage> {
    return json(this.baseUrl, "PATCH", `/v1/inbox/${encodeURIComponent(id)}`, { body: { read }, idempotencyKey, signal });
  },

  answerInboxMessage(
    id: string,
    request: AnswerInboxRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<InboxMessage> {
    return json(this.baseUrl, "POST", `/v1/inbox/${encodeURIComponent(id)}/answer`, {
      body: request,
      idempotencyKey,
      signal,
    });
  },

  withdrawInboxMessage(id: string, idempotencyKey: string, signal?: AbortSignal): Promise<InboxMessage> {
    return json(this.baseUrl, "PATCH", `/v1/inbox/${encodeURIComponent(id)}`, {
      body: { withdraw: true },
      idempotencyKey,
      signal,
    });
  },

  /** List bounded Space Chat messages (`visibility = 'space'`), newest first. */
  async listSpaceMessages(
    spaceId: string,
    before: string | null = null,
    signal?: AbortSignal,
    limit = 30,
  ): Promise<SpaceMessagesPage> {
    return json(this.baseUrl, "GET", `/v1/spaces/${encodeURIComponent(spaceId)}/messages`,
      { query: { before, limit }, signal },
    );
  },

  /** Post a standalone Admin message to Space Chat with optional `@mention` routing. */
  async postSpaceMessage(
    spaceId: string,
    request: PostSpaceMessageRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<SpaceMessage> {
    return json(this.baseUrl, "POST",
      `/v1/spaces/${encodeURIComponent(spaceId)}/messages`,
      { body: request, idempotencyKey, signal },
    );
  },
} satisfies ThisType<HubClientOptions>;
