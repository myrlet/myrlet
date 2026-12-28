import type { HubClientOptions } from "./client";
import { json } from "./transport";
import type {
  DocumentRecord,
  DocumentRevisionsResponse,
  PromptListResponse,
  PromptRecord,
  PutDocumentRequest,
  RemovePromptResponse,
  RoleListResponse,
  RoleRecord,
  UpdatePromptRequest,
} from "./types";

export const collaboration = {
  /** Configured Prompts only (metadata, id-ordered), one per configured scope. */
  async listPrompts(signal?: AbortSignal): Promise<PromptListResponse> {
    return json(this.baseUrl, "GET", "/v1/prompts", { signal });
  },

  /** One scoped Prompt's full Markdown text; `404` when the scope is not configured. */
  async getPrompt(promptId: string, signal?: AbortSignal): Promise<PromptRecord> {
    return json(this.baseUrl, "GET", `/v1/prompts/${encodeURIComponent(promptId)}`, { signal });
  },

  /** Create or replace the one Prompt for a scope (Admin only). */
  async updatePrompt(promptId: string, request: UpdatePromptRequest): Promise<PromptRecord> {
    return json(this.baseUrl, "PUT", `/v1/prompts/${encodeURIComponent(promptId)}`, { body: request });
  },

  /** Delete the Prompt configured for a scope; `404` when it is not configured. */
  async deletePrompt(promptId: string): Promise<RemovePromptResponse> {
    return json(this.baseUrl, "DELETE", `/v1/prompts/${encodeURIComponent(promptId)}`);
  },

  /** List all static Role blueprints, name-ordered. */
  async listRoles(signal?: AbortSignal): Promise<RoleListResponse> {
    return json(this.baseUrl, "GET", "/v1/roles", { signal });
  },

  /** Read one Role blueprint by canonical slug. */
  async getRole(name: string, signal?: AbortSignal): Promise<RoleRecord> {
    return json(this.baseUrl, "GET", `/v1/roles/${encodeURIComponent(name)}`, { signal });
  },

  /** Read a coordinator document (`hub:memory`, `space:<id>:board`, `space:<id>:memory`). */
  async getDocument(id: string, signal?: AbortSignal): Promise<DocumentRecord> {
    return json(this.baseUrl, "GET", `/v1/documents/${encodeURIComponent(id)}`, { signal });
  },

  /** Replace a coordinator document with optimistic locking (`expectedRevision`). */
  async putDocument(id: string, request: PutDocumentRequest, signal?: AbortSignal): Promise<DocumentRecord> {
    return json(this.baseUrl, "PUT", `/v1/documents/${encodeURIComponent(id)}`, { body: request, signal });
  },

  /** List up to five retained prior revisions for a coordinator document. */
  async listDocumentRevisions(
    id: string,
    revision?: number,
    signal?: AbortSignal,
  ): Promise<DocumentRevisionsResponse> {
    return json(this.baseUrl, "GET", `/v1/documents/${encodeURIComponent(id)}/revisions`,
      { query: { revision }, signal },
    );
  },
} satisfies ThisType<HubClientOptions>;
