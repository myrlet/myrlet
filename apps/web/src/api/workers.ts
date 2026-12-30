import type { HubClientOptions } from "./client";
import { json } from "./transport";
import type {
  CapabilityListResponse,
  CreateCapabilityRequest,
  CreateCapabilityResponse,
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
  RemoveCapabilityResponse,
  RotateWorkerResponse,
  WorkerDetail,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "./types";

export const workers = {
  /** One Worker's detail, inventory, and the Task IDs it could claim next. */
  async getWorker(workerId: string, signal?: AbortSignal): Promise<WorkerDetail> {
    return json(this.baseUrl, "GET", `/v1/workers/${encodeURIComponent(workerId)}`, { signal });
  },

  /** Update a Worker's permission tier or display name (Admin only). */
  async updateWorker(workerId: string, request: WorkerUpdateRequest): Promise<WorkerUpdateResponse> {
    return json(this.baseUrl, "PATCH", `/v1/workers/${encodeURIComponent(workerId)}`, { body: request });
  },

  /** Issue a short-lived one-time Worker pairing code. */
  async createEnrollmentCode(request: CreateEnrollmentCodeRequest): Promise<CreateEnrollmentCodeResponse> {
    return json(this.baseUrl, "POST", "/v1/enrollment-codes", { body: request });
  },

  /** Rotate a Worker's bearer credential (fences its live WSS session). */
  async rotateWorker(workerId: string): Promise<RotateWorkerResponse> {
    return json(this.baseUrl, "POST", `/v1/workers/${encodeURIComponent(workerId)}/rotate`);
  },

  /** Revoke a Worker's credential and disconnect its live WSS session. */
  async revokeWorker(workerId: string): Promise<void> {
    await json(this.baseUrl, "POST", `/v1/workers/${encodeURIComponent(workerId)}/revoke`);
  },

  /** Approve a pending Worker so it may claim Tasks. */
  async approveWorker(workerId: string): Promise<void> {
    await json(this.baseUrl, "POST", `/v1/workers/${encodeURIComponent(workerId)}/approve`);
  },

  /** The Admin-managed capability list, available to any authenticated tier. */
  async listCapabilities(signal?: AbortSignal): Promise<CapabilityListResponse> {
    return json(this.baseUrl, "GET", "/v1/capabilities", { signal });
  },

  /** Add one capability; a duplicate name returns `409`. */
  async createCapability(request: CreateCapabilityRequest): Promise<CreateCapabilityResponse> {
    return json(this.baseUrl, "POST", "/v1/capabilities", { body: request });
  },

  /** Remove one capability; `409` while an unfinished Task still requires it. */
  async deleteCapability(name: string): Promise<RemoveCapabilityResponse> {
    return json(this.baseUrl, "DELETE", `/v1/capabilities/${encodeURIComponent(name)}`);
  },
} satisfies ThisType<HubClientOptions>;
