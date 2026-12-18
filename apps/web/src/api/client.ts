/**
 * Typed Hub Admin API client.
 *
 * The browser authenticates with the Hub-set HttpOnly `myrlet_admin` cookie, so the
 * client holds no token: every request is same-origin credentialed. SSE framing and
 * the stream loop live in `api/events.ts`; shared URL, JSON, and error plumbing lives
 * in `api/http.ts`.
 */

import type {
  AdminCredentialListResponse,
  AnswerInboxRequest,
  IssueAdminCredentialResponse,
  CapabilityListResponse,
  CreateCapabilityRequest,
  CreateCapabilityResponse,
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
  CreateScheduleRequest,
  CreateSpaceRequest,
  DeleteRoleResponse,
  DeleteScheduleResponse,
  DeleteSpaceGrantResponse,
  DeleteSpaceResponse,
  DocumentRecord,
  DocumentRevisionsResponse,
  GlobalSnapshot,
  InboxMessage,
  InboxPage,
  InboxSummaryPage,
  PostSpaceMessageRequest,
  PromptListResponse,
  PromptRecord,
  PutDocumentRequest,
  PutRoleRequest,
  PutSpaceGrantRequest,
  RemoveCapabilityResponse,
  RemovePromptResponse,
  RoleListResponse,
  RoleRecord,
  RotateWorkerResponse,
  RoundDetail,
  RoundPage,
  ScheduleListResponse,
  ScheduleRecord,
  SecurityTrustSettings,
  Space,
  SpaceGrant,
  SpaceGrantList,
  SpaceListResponse,
  SpaceMessage,
  SpaceMessagesPage,
  TaskEligibility,
  TaskActivityResponse,
  TaskListResponse,
  TaskReadResponse,
  TaskTreeDirection,
  TaskTreeResponse,
  UpdatePromptRequest,
  UpdateScheduleRequest,
  UpdateSecurityTrustRequest,
  UpdateSpaceRequest,
  WorkerDetail,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "./types";
import { openEventStream } from "./events";
import type { EventStreamHandlers, EventStreamOutcome } from "./events";
import {
  HubApiError,
  buildUrl,
  credentialedRequest,
  errorFromBody,
  isAbortError,
  normalizeBaseUrl,
  parseJson,
  type QueryParams,
} from "./http";

export interface HubClientOptions {
  /** Hub origin such as `https://hub.example:4140`; `""` means same-origin. */
  readonly baseUrl: string;
}

type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

interface RequestOptions {
  readonly body?: unknown;
  readonly idempotencyKey?: string;
  readonly signal?: AbortSignal;
  readonly query?: QueryParams;
}

/** Read `HubClient` — construct one per authenticated session. */
export class HubClient {
  /** Normalized base URL (`""` = same-origin). */
  readonly baseUrl: string;

  constructor(options: HubClientOptions) {
    this.baseUrl = normalizeBaseUrl(options.baseUrl);
  }

  listInbox(cursor: string | null, signal?: AbortSignal, limit?: number): Promise<InboxPage> {
    return this.request("GET", "/v1/inbox", { query: { cursor: cursor ?? undefined, limit }, signal });
  }

  getInboxMessage(id: string, signal?: AbortSignal): Promise<InboxMessage> {
    return this.request("GET", `/v1/inbox/${encodeURIComponent(id)}`, { signal });
  }

  getInboxSummary(cursor: string | null = null, signal?: AbortSignal, limit?: number): Promise<InboxSummaryPage> {
    return this.request("GET", "/v1/inbox/summary", { query: { cursor: cursor ?? undefined, limit }, signal });
  }

  setInboxRead(id: string, read: boolean, idempotencyKey: string, signal?: AbortSignal): Promise<InboxMessage> {
    return this.request("PATCH", `/v1/inbox/${encodeURIComponent(id)}`, { body: { read }, idempotencyKey, signal });
  }

  answerInboxMessage(
    id: string,
    request: AnswerInboxRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<InboxMessage> {
    return this.request("POST", `/v1/inbox/${encodeURIComponent(id)}/answer`, {
      body: request,
      idempotencyKey,
      signal,
    });
  }

  withdrawInboxMessage(id: string, idempotencyKey: string, signal?: AbortSignal): Promise<InboxMessage> {
    return this.request("PATCH", `/v1/inbox/${encodeURIComponent(id)}`, {
      body: { withdraw: true },
      idempotencyKey,
      signal,
    });
  }

  /* -------------------------------- Reads ------------------------------ */

  /** Primary read view: workers and bounded Task summaries. */
  async getSnapshot(signal?: AbortSignal): Promise<GlobalSnapshot> {
    const snapshot = await this.request<GlobalSnapshot>("GET", "/v1/snapshot", { signal });
    if (!snapshot.tasksTruncated) return snapshot;
    // A Snapshot carries no list cursor. Start at the head of the list and replace
    // its entire Task slice, retaining the fleet from the same refresh.
    const page = await this.readTaskSummaries(undefined, signal);
    return { ...snapshot, tasks: page.tasks, tasksTruncated: page.truncated, totalTasks: page.totalTasks };
  }

  /** Keep the workspace within one list limit and a selected branch within one tree
   * limit. Follow the Hub cursor even when the byte budget stops a page early. */
  async readTaskSummaries(parentTaskId?: string, signal?: AbortSignal): Promise<TaskListResponse> {
    const limit = parentTaskId === undefined ? 2000 : 500;
    const tasks: TaskListResponse["tasks"] = [];
    let cursor: string | null = null;
    while (true) {
      const page: TaskListResponse = await this.request("GET", "/v1/tasks", {
        query: { parentTaskId, cursor, limit: limit - tasks.length }, signal,
      });
      tasks.push(...page.tasks);
      if (!page.truncated || tasks.length >= limit) return { ...page, tasks };
      if (!page.nextCursor || page.nextCursor === cursor || page.tasks.length === 0) {
        throw new HubApiError(0, "InvalidResponse", "The Task list did not advance.");
      }
      cursor = page.nextCursor;
    }
  }

  /** Authoritative Task record, its claim, derived Round stats, and run record. */
  async getTask(taskId: string, signal?: AbortSignal): Promise<TaskReadResponse> {
    return this.request<TaskReadResponse>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}`,
      { signal },
    );
  }

  /**
   * One ascending page of the Task's Round history. Pass the previous page's
   * `nextAfter` as `after` to continue.
   */
  async getTaskRounds(
    taskId: string,
    after?: number | null,
    limit = 20,
    signal?: AbortSignal,
  ): Promise<RoundPage> {
    return this.request<RoundPage>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}/rounds`,
      { query: { after, limit }, signal },
    );
  }

  /** One Round's summary, latest plan, and final result text. */
  async getTaskRound(
    taskId: string,
    number: number,
    signal?: AbortSignal,
  ): Promise<RoundDetail> {
    return this.request<RoundDetail>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}/rounds/${number}`,
      { signal },
    );
  }

  /**
   * One page of the Task's Activity timeline, ordered by `seq`. Pass the
   * previous page's `nextSeq` as `after` to continue. Activity is not filtered
   * by Round.
   */
  async getTaskActivity(
    taskId: string,
    after?: number | null,
    limit = 100,
    signal?: AbortSignal,
  ): Promise<TaskActivityResponse> {
    return this.request<TaskActivityResponse>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}/activity`,
      { query: { after, limit }, signal },
    );
  }

  /**
   * Download one confirmed Artifact of a Task's Deliverable.
   * Returns `404 NotFound` when the Artifact is absent, unconfirmed, or unverifiable.
   */
  async getTaskArtifact(
    taskId: string,
    artifactId: string,
    signal?: AbortSignal,
  ): Promise<Blob> {
    return this.downloadBlob(
      `/v1/tasks/${encodeURIComponent(taskId)}/deliverable/artifacts/${encodeURIComponent(artifactId)}`,
      signal,
    );
  }

  /**
   * Download the raw uncompressed Harness stdout archive (`events.jsonl`) for a Task.
   * Returns `404 NotFound` when the archive is absent, unconfirmed, or expired.
   */
  async getTaskArchive(taskId: string, signal?: AbortSignal): Promise<Blob> {
    return this.downloadBlob(
      `/v1/tasks/${encodeURIComponent(taskId)}/archive`,
      signal,
    );
  }

  private async downloadBlob(path: string, signal?: AbortSignal): Promise<Blob> {
    const response = await this.send(
      "GET",
      path,
      { signal },
      "application/octet-stream, application/json",
    );

    if (!response.ok) {
      const text = await response.text().catch(() => "");
      throw errorFromBody(response.status, parseJson(text));
    }

    return response.blob();
  }

  /** Bounded ancestors or descendants of one Task (simple limit, no cursor). */
  async getTaskTree(
    taskId: string,
    direction: TaskTreeDirection = "descendants",
    maxDepth = 5,
    limit = 200,
    signal?: AbortSignal,
  ): Promise<TaskTreeResponse> {
    return this.request<TaskTreeResponse>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}/tree`,
      { query: { direction, maxDepth, limit }, signal },
    );
  }

  /* ------------------------------- Prompts ----------------------------- */

  /** Configured Prompts only (metadata, id-ordered), one per configured scope. */
  async listPrompts(signal?: AbortSignal): Promise<PromptListResponse> {
    return this.request<PromptListResponse>("GET", "/v1/prompts", { signal });
  }

  /** One scoped Prompt's full Markdown text; `404` when the scope is not configured. */
  async getPrompt(promptId: string, signal?: AbortSignal): Promise<PromptRecord> {
    return this.request<PromptRecord>(
      "GET",
      `/v1/prompts/${encodeURIComponent(promptId)}`,
      { signal },
    );
  }

  /** Create or replace the one Prompt for a scope (Admin only). */
  async updatePrompt(
    promptId: string,
    request: UpdatePromptRequest,
  ): Promise<PromptRecord> {
    return this.request<PromptRecord>(
      "PUT",
      `/v1/prompts/${encodeURIComponent(promptId)}`,
      { body: request },
    );
  }

  /** Delete the Prompt configured for a scope; `404` when it is not configured. */
  async deletePrompt(promptId: string): Promise<RemovePromptResponse> {
    return this.request<RemovePromptResponse>(
      "DELETE",
      `/v1/prompts/${encodeURIComponent(promptId)}`,
    );
  }

  /* ------------------------------- Workers ----------------------------- */

  /** One Worker's detail, inventory, and the Task IDs it could claim next. */
  async getWorker(workerId: string): Promise<WorkerDetail> {
    return this.request<WorkerDetail>(
      "GET",
      `/v1/workers/${encodeURIComponent(workerId)}`,
    );
  }

  /** Update a Worker's permission tier or display name (Admin only). */
  async updateWorker(
    workerId: string,
    request: WorkerUpdateRequest,
  ): Promise<WorkerUpdateResponse> {
    return this.request<WorkerUpdateResponse>(
      "PATCH",
      `/v1/workers/${encodeURIComponent(workerId)}`,
      { body: request },
    );
  }

  /** Issue a short-lived one-time Worker pairing code. */
  async createEnrollmentCode(
    request: CreateEnrollmentCodeRequest,
  ): Promise<CreateEnrollmentCodeResponse> {
    return this.request<CreateEnrollmentCodeResponse>("POST", "/v1/enrollment-codes", {
      body: request,
    });
  }

  /** Rotate a Worker's bearer credential (fences its live WSS session). */
  async rotateWorker(workerId: string): Promise<RotateWorkerResponse> {
    return this.request<RotateWorkerResponse>(
      "POST",
      `/v1/workers/${encodeURIComponent(workerId)}/rotate`,
    );
  }

  /** Revoke a Worker's credential and disconnect its live WSS session. */
  async revokeWorker(workerId: string): Promise<void> {
    await this.request<void>("POST", `/v1/workers/${encodeURIComponent(workerId)}/revoke`);
  }

  /** Approve a pending Worker so it may claim Tasks. */
  async approveWorker(workerId: string): Promise<void> {
    await this.request<void>("POST", `/v1/workers/${encodeURIComponent(workerId)}/approve`);
  }

  /* ----------------------------- Capabilities -------------------------- */

  /** The Admin-managed capability list, available to any authenticated tier. */
  async listCapabilities(): Promise<CapabilityListResponse> {
    return this.request<CapabilityListResponse>("GET", "/v1/capabilities");
  }

  getTaskEligibility(id: string, signal?: AbortSignal): Promise<TaskEligibility> {
    return this.request("GET", `/v1/tasks/${encodeURIComponent(id)}/eligibility`, { signal });
  }

  listSpaceGrants(id: string, signal?: AbortSignal): Promise<SpaceGrantList> {
    return this.request("GET", `/v1/spaces/${encodeURIComponent(id)}/grants`, { signal });
  }

  /** Create or change one explicit per-Space Worker grant (Admin only). */
  async putSpaceGrant(
    spaceId: string,
    workerId: string,
    request: PutSpaceGrantRequest,
  ): Promise<SpaceGrant> {
    return this.request<SpaceGrant>(
      "PUT",
      `/v1/spaces/${encodeURIComponent(spaceId)}/grants/${encodeURIComponent(workerId)}`,
      { body: request },
    );
  }

  /** Revoke one explicit per-Space Worker grant (Admin only). */
  async deleteSpaceGrant(
    spaceId: string,
    workerId: string,
  ): Promise<DeleteSpaceGrantResponse> {
    return this.request<DeleteSpaceGrantResponse>(
      "DELETE",
      `/v1/spaces/${encodeURIComponent(spaceId)}/grants/${encodeURIComponent(workerId)}`,
    );
  }

  /** The Space catalog (Owner/Admin). */
  async listSpaces(): Promise<SpaceListResponse> {
    return this.request<SpaceListResponse>("GET", "/v1/spaces");
  }

  /** Create one Space (Admin only); duplicate ID returns `409`. */
  async createSpace(request: CreateSpaceRequest): Promise<Space> {
    return this.request<Space>("POST", "/v1/spaces", { body: request });
  }

  /** Rename one Space (Admin only). */
  async updateSpace(id: string, request: UpdateSpaceRequest): Promise<Space> {
    return this.request<Space>("PATCH", `/v1/spaces/${encodeURIComponent(id)}`, {
      body: request,
    });
  }

  /** Delete an unreferenced Space (Admin only); `general` or referenced returns `409`. */
  async deleteSpace(id: string): Promise<DeleteSpaceResponse> {
    return this.request<DeleteSpaceResponse>("DELETE", `/v1/spaces/${encodeURIComponent(id)}`);
  }

  /** Add one capability; a duplicate name returns `409`. */
  async createCapability(
    request: CreateCapabilityRequest,
  ): Promise<CreateCapabilityResponse> {
    return this.request<CreateCapabilityResponse>("POST", "/v1/capabilities", {
      body: request,
    });
  }

  /** Remove one capability; `409` while an unfinished Task still requires it. */
  async deleteCapability(name: string): Promise<RemoveCapabilityResponse> {
    return this.request<RemoveCapabilityResponse>(
      "DELETE",
      `/v1/capabilities/${encodeURIComponent(name)}`,
    );
  }

  /** Read the single Hub-wide Security & Trust policy. */
  async getSecurityTrust(signal?: AbortSignal): Promise<SecurityTrustSettings> {
    return this.request<SecurityTrustSettings>("GET", "/v1/settings/security-trust", { signal });
  }

  /** Update the policy; an omitted field keeps its stored value. */
  async updateSecurityTrust(
    request: UpdateSecurityTrustRequest,
  ): Promise<SecurityTrustSettings> {
    return this.request<SecurityTrustSettings>("PATCH", "/v1/settings/security-trust", {
      body: request,
    });
  }

  /* --------------------------- Admin onboarding ------------------------ */

  /** Issue one per-device Admin CLI credential; the secret is returned once. */
  async issueAdminCredential(): Promise<IssueAdminCredentialResponse> {
    return this.request<IssueAdminCredentialResponse>("POST", "/v1/admin/credentials");
  }

  /** Issued Admin CLI credentials (never token material). */
  async listAdminCredentials(): Promise<AdminCredentialListResponse> {
    return this.request<AdminCredentialListResponse>("GET", "/v1/admin/credentials");
  }

  /** Revoke another Admin CLI credential. */
  async revokeAdminCredential(credentialId: string): Promise<void> {
    await this.request<void>(
      "DELETE",
      `/v1/admin/credentials/${encodeURIComponent(credentialId)}`,
    );
  }

  /* ------------------------------- Roles ------------------------------- */

  /** List all static Role blueprints, name-ordered. */
  async listRoles(signal?: AbortSignal): Promise<RoleListResponse> {
    return this.request<RoleListResponse>("GET", "/v1/roles", { signal });
  }

  /** Read one Role blueprint by canonical slug. */
  async getRole(name: string, signal?: AbortSignal): Promise<RoleRecord> {
    return this.request<RoleRecord>("GET", `/v1/roles/${encodeURIComponent(name)}`, { signal });
  }

  /** Create or replace one static Role blueprint (Admin-only). */
  async putRole(name: string, request: PutRoleRequest, signal?: AbortSignal): Promise<RoleRecord> {
    return this.request<RoleRecord>("PUT", `/v1/roles/${encodeURIComponent(name)}`, {
      body: request,
      signal,
    });
  }

  /** Delete one Role blueprint (Admin-only). */
  async deleteRole(name: string, signal?: AbortSignal): Promise<DeleteRoleResponse> {
    return this.request<DeleteRoleResponse>("DELETE", `/v1/roles/${encodeURIComponent(name)}`, { signal });
  }

  /* ----------------------- Coordinator Documents ----------------------- */

  /** Read a coordinator document (`hub:memory`, `space:<id>:board`, `space:<id>:memory`). */
  async getDocument(id: string, signal?: AbortSignal): Promise<DocumentRecord> {
    return this.request<DocumentRecord>("GET", `/v1/documents/${encodeURIComponent(id)}`, { signal });
  }

  /** Replace a coordinator document with optimistic locking (`expectedRevision`). */
  async putDocument(id: string, request: PutDocumentRequest, signal?: AbortSignal): Promise<DocumentRecord> {
    return this.request<DocumentRecord>("PUT", `/v1/documents/${encodeURIComponent(id)}`, {
      body: request,
      signal,
    });
  }

  /** List up to five retained prior revisions for a coordinator document. */
  async listDocumentRevisions(
    id: string,
    revision?: number,
    signal?: AbortSignal,
  ): Promise<DocumentRevisionsResponse> {
    return this.request<DocumentRevisionsResponse>(
      "GET",
      `/v1/documents/${encodeURIComponent(id)}/revisions`,
      { query: { revision }, signal },
    );
  }

  /* ----------------------------- Space Chat ---------------------------- */

  /** List bounded Space Chat messages (`visibility = 'space'`), newest first. */
  async listSpaceMessages(
    spaceId: string,
    before: string | null = null,
    signal?: AbortSignal,
    limit = 30,
  ): Promise<SpaceMessagesPage> {
    return this.request<SpaceMessagesPage>(
      "GET",
      `/v1/spaces/${encodeURIComponent(spaceId)}/messages`,
      { query: { before: before ?? undefined, limit }, signal },
    );
  }

  /** Post a standalone Admin message to Space Chat with optional `@mention` routing. */
  async postSpaceMessage(
    spaceId: string,
    request: PostSpaceMessageRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<SpaceMessage> {
    return this.request<SpaceMessage>(
      "POST",
      `/v1/spaces/${encodeURIComponent(spaceId)}/messages`,
      { body: request, idempotencyKey, signal },
    );
  }

  /* ----------------------------- Schedules ----------------------------- */

  /** List all standalone Schedules (Owner/Admin). */
  async listSchedules(signal?: AbortSignal): Promise<ScheduleListResponse> {
    return this.request<ScheduleListResponse>("GET", "/v1/schedules", { signal });
  }

  /** Create a standalone Schedule (`Idempotency-Key` required). */
  async createSchedule(
    request: CreateScheduleRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<ScheduleRecord> {
    return this.request<ScheduleRecord>("POST", "/v1/schedules", {
      body: request,
      idempotencyKey,
      signal,
    });
  }

  /** Update a standalone Schedule (`Idempotency-Key` required). */
  async updateSchedule(
    id: string,
    request: UpdateScheduleRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<ScheduleRecord> {
    return this.request<ScheduleRecord>("PATCH", `/v1/schedules/${encodeURIComponent(id)}`, {
      body: request,
      idempotencyKey,
      signal,
    });
  }

  /** Delete a standalone Schedule (`Idempotency-Key` required). */
  async deleteSchedule(
    id: string,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<DeleteScheduleResponse> {
    return this.request<DeleteScheduleResponse>("DELETE", `/v1/schedules/${encodeURIComponent(id)}`, {
      idempotencyKey,
      signal,
    });
  }

  /* -------------------------------- SSE -------------------------------- */

  /** Stream invalidation hints; framing and lifecycle live in `api/events.ts`. */
  async openEvents(
    signal: AbortSignal,
    handlers: EventStreamHandlers,
  ): Promise<EventStreamOutcome> {
    return openEventStream({
      baseUrl: this.baseUrl,
      signal,
      handlers,
    });
  }

  /* ----------------------------- Internals ----------------------------- */

  private async send(
    method: HttpMethod,
    path: string,
    options: RequestOptions,
    accept = "application/json",
  ): Promise<Response> {
    const headers: Record<string, string> = { Accept: accept };
    if (options.idempotencyKey) headers["Idempotency-Key"] = options.idempotencyKey;
    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    try {
      return await fetch(buildUrl(this.baseUrl, path, options.query), {
        method,
        headers,
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
        signal: options.signal,
        cache: "no-store",
        ...credentialedRequest(),
      });
    } catch (error) {
      if (isAbortError(error)) throw error;
      throw new HubApiError(
        0,
        "NetworkError",
        "The Hub could not be reached. Check the Hub URL and that the Hub is running.",
      );
    }
  }

  private async request<T>(
    method: HttpMethod,
    path: string,
    options: RequestOptions = {},
  ): Promise<T> {
    const response = await this.send(method, path, options);
    if (response.status === 204) {
      return undefined as T;
    }

    const text = await response.text();
    const parsed = parseJson(text);

    if (!response.ok) {
      throw errorFromBody(response.status, parsed);
    }

    if (parsed === undefined) {
      throw new HubApiError(
        response.status,
        "InvalidResponse",
        "The Hub returned a response that could not be read.",
      );
    }

    return parsed as T;
  }
}
