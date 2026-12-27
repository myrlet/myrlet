import type { HubClientOptions } from "./client";
import { json } from "./transport";
import type {
  CreateSpaceRequest,
  DeleteSpaceGrantResponse,
  DeleteSpaceResponse,
  PutSpaceGrantRequest,
  Space,
  SpaceGrant,
  SpaceGrantList,
  SpaceListResponse,
  UpdateSpaceRequest,
} from "./types";

export const spaces = {
  /** The Space catalog (Owner/Admin). */
  async listSpaces(): Promise<SpaceListResponse> {
    return json(this.baseUrl, "GET", "/v1/spaces");
  },

  /** Create one Space (Admin only); duplicate ID returns `409`. */
  async createSpace(request: CreateSpaceRequest): Promise<Space> {
    return json(this.baseUrl, "POST", "/v1/spaces", { body: request });
  },

  /** Rename one Space (Admin only). */
  async updateSpace(id: string, request: UpdateSpaceRequest): Promise<Space> {
    return json(this.baseUrl, "PATCH", `/v1/spaces/${encodeURIComponent(id)}`, { body: request });
  },

  /** Delete an unreferenced Space (Admin only); `general` or referenced returns `409`. */
  async deleteSpace(id: string): Promise<DeleteSpaceResponse> {
    return json(this.baseUrl, "DELETE", `/v1/spaces/${encodeURIComponent(id)}`);
  },

  listSpaceGrants(id: string, signal?: AbortSignal): Promise<SpaceGrantList> {
    return json(this.baseUrl, "GET", `/v1/spaces/${encodeURIComponent(id)}/grants`, { signal });
  },

  /** Create or change one explicit per-Space Worker grant (Admin only). */
  async putSpaceGrant(
    spaceId: string,
    workerId: string,
    request: PutSpaceGrantRequest,
  ): Promise<SpaceGrant> {
    return json(this.baseUrl, "PUT",
      `/v1/spaces/${encodeURIComponent(spaceId)}/grants/${encodeURIComponent(workerId)}`,
      { body: request },
    );
  },

  /** Revoke one explicit per-Space Worker grant (Admin only). */
  async deleteSpaceGrant(spaceId: string, workerId: string): Promise<DeleteSpaceGrantResponse> {
    return json(this.baseUrl, "DELETE",
      `/v1/spaces/${encodeURIComponent(spaceId)}/grants/${encodeURIComponent(workerId)}`,
    );
  },
} satisfies ThisType<HubClientOptions>;
