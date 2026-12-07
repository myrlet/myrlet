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
  AdminDeviceRequestListResponse,
  CapabilityListResponse,
  CreateCapabilityRequest,
  CreateCapabilityResponse,
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
  GlobalSnapshot,
  HealthResponse,
  PromptListResponse,
  PromptRecord,
  RemoveCapabilityResponse,
  RemovePromptResponse,
  RotateWorkerResponse,
  SecurityTrustSettings,
  SpaceListResponse,
  TaskActivityResponse,
  TaskControlReply,
  TaskControlRequest,
  TaskReadResponse,
  TaskTreeDirection,
  TaskTreeResponse,
  UpdatePromptRequest,
  UpdateSecurityTrustRequest,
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
  readonly signal?: AbortSignal;
  readonly query?: QueryParams;
}

const NETWORK_ERROR_CODE = "NetworkError";

/**
 * Public reachability probe. A successful HTTP response establishes reachability
 * even when the body carries no readable Hub ID.
 */
export async function probeHubHealth(
  baseUrl: string,
): Promise<{ ok: boolean; hubId?: string }> {
  let response: Response;
  try {
    response = await fetch(`${normalizeBaseUrl(baseUrl)}/health`, {
      method: "GET",
      headers: { Accept: "application/json" },
      cache: "no-store",
    });
  } catch {
    return { ok: false };
  }

  if (!response.ok) {
    return { ok: false };
  }

  try {
    const body: unknown = await response.json();
    if (typeof body === "object" && body !== null) {
      const record = body as Partial<HealthResponse> & Record<string, unknown>;
      return {
        ok: true,
        hubId: typeof record.hubId === "string" ? record.hubId : undefined,
      };
    }
  } catch {
    // A reachable process with an unreadable body is still reachable.
  }

  return { ok: true };
}

/** Read `HubClient` — construct one per authenticated session. */
export class HubClient {
  /** Normalized base URL (`""` = same-origin). */
  readonly baseUrl: string;

  constructor(options: HubClientOptions) {
    this.baseUrl = normalizeBaseUrl(options.baseUrl);
  }

  /* -------------------------------- Reads ------------------------------ */

  /** Primary read view: workers, bounded Task summaries, and `eventCursor`. */
  async getSnapshot(): Promise<GlobalSnapshot> {
    return this.request<GlobalSnapshot>("GET", "/v1/snapshot");
  }

  /** Authoritative Task record, its claim, latest Progress, and run record. */
  async getTask(taskId: string, signal?: AbortSignal): Promise<TaskReadResponse> {
    return this.request<TaskReadResponse>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}`,
      { signal },
    );
  }

  /**
   * One page of the Task's Activity timeline, ordered by `seq`. Pass the
   * previous page's `nextSeq` as `after` to continue.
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
   * Relay one live Pause, Resume or Append Message to the claiming Worker's
   * native execution. `requestId` is the end-to-end idempotency key: re-sending
   * the same request with the same ID returns the recorded answer instead of
   * applying twice. Nothing is persisted and no event follows; re-read status.
   */
  async sendTaskControl(
    taskId: string,
    request: TaskControlRequest,
    signal?: AbortSignal,
  ): Promise<TaskControlReply> {
    return this.request<TaskControlReply>(
      "POST",
      `/v1/tasks/${encodeURIComponent(taskId)}/control`,
      { body: request, signal },
    );
  }

  /**
   * Read the live execution condition of a dispatched Task. The Hub relays a
   * `status` request to the claiming Worker; an unreachable Worker answers
   * `unavailable` rather than an error.
   */
  async getTaskControl(
    taskId: string,
    signal?: AbortSignal,
  ): Promise<TaskControlReply> {
    return this.request<TaskControlReply>(
      "GET",
      `/v1/tasks/${encodeURIComponent(taskId)}/control`,
      { signal },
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
    let response: Response;
    try {
      response = await fetch(buildUrl(this.baseUrl, path), {
        method: "GET",
        headers: {
          Accept: "application/octet-stream, application/json",
        },
        signal,
        cache: "no-store",
        ...credentialedRequest(),
      });
    } catch (error) {
      if (isAbortError(error)) {
        throw error;
      }
      throw new HubApiError(
        0,
        NETWORK_ERROR_CODE,
        "The Hub could not be reached. Check the Hub URL and that the Hub is running.",
      );
    }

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

  /** Update a Worker's permission tier, display name, or roles (Admin only). */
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

  /** The Space catalog (Owner/Admin). */
  async listSpaces(): Promise<SpaceListResponse> {
    return this.request<SpaceListResponse>("GET", "/v1/spaces");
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
  async getSecurityTrust(): Promise<SecurityTrustSettings> {
    return this.request<SecurityTrustSettings>("GET", "/v1/settings/security-trust");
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

  /** Pending Admin CLI Device Authorization requests (never device codes). */
  async listAdminDeviceRequests(): Promise<AdminDeviceRequestListResponse> {
    return this.request<AdminDeviceRequestListResponse>("GET", "/v1/admin/device-requests");
  }

  /** Approve one pending CLI Device Authorization request. */
  async approveAdminDeviceRequest(requestId: string): Promise<void> {
    await this.request<void>(
      "POST",
      `/v1/admin/device-requests/${encodeURIComponent(requestId)}/approve`,
    );
  }

  /** Deny one pending CLI Device Authorization request. */
  async denyAdminDeviceRequest(requestId: string): Promise<void> {
    await this.request<void>(
      "POST",
      `/v1/admin/device-requests/${encodeURIComponent(requestId)}/deny`,
    );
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

  /* -------------------------------- SSE -------------------------------- */

  /** Stream invalidation hints; framing and lifecycle live in `api/events.ts`. */
  async openEvents(
    cursor: number | null | undefined,
    signal: AbortSignal,
    handlers: EventStreamHandlers,
  ): Promise<EventStreamOutcome> {
    return openEventStream({
      baseUrl: this.baseUrl,
      cursor,
      signal,
      handlers,
    });
  }

  /* ----------------------------- Internals ----------------------------- */

  private async request<T>(
    method: HttpMethod,
    path: string,
    options: RequestOptions = {},
  ): Promise<T> {
    const headers: Record<string, string> = { Accept: "application/json" };
    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
    }

    let response: Response;
    try {
      response = await fetch(buildUrl(this.baseUrl, path, options.query), {
        method,
        headers,
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
        signal: options.signal,
        cache: "no-store",
        ...credentialedRequest(),
      });
    } catch (error) {
      if (isAbortError(error)) {
        throw error;
      }
      throw new HubApiError(
        0,
        NETWORK_ERROR_CODE,
        "The Hub could not be reached. Check the Hub URL and that the Hub is running.",
      );
    }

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
