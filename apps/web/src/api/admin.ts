import type { HubClientOptions } from "./client";
import { parseJson, readErrorFields } from "./http";
import { json, send } from "./transport";
import type {
  AdminCredentialListResponse,
  HubHealthResponse,
  IssueAdminCredentialRequest,
  IssueAdminCredentialResponse,
  SecurityTrustSettings,
  UpdateSecurityTrustRequest,
  WebhookDeliveryReceipt,
  WebhookListResponse,
  WebhookTestResponse,
} from "./types";

export const admin = {
  /** Read unauthenticated liveness plus the Hub's optional build identity. */
  async health(signal?: AbortSignal): Promise<HubHealthResponse> {
    return json(this.baseUrl, "GET", "/v1/health", { signal });
  },

  /** Read the single Hub-wide Security & Trust policy. */
  async getSecurityTrust(signal?: AbortSignal): Promise<SecurityTrustSettings> {
    return json(this.baseUrl, "GET", "/v1/settings/security-trust", { signal });
  },

  /** Update the policy; an omitted field keeps its stored value. */
  async updateSecurityTrust(request: UpdateSecurityTrustRequest): Promise<SecurityTrustSettings> {
    return json(this.baseUrl, "PATCH", "/v1/settings/security-trust", { body: request });
  },

  /** Issue one per-device CLI/API credential; the secret is returned once. */
  async issueAdminCredential(request?: IssueAdminCredentialRequest): Promise<IssueAdminCredentialResponse> {
    return json(this.baseUrl, "POST", "/v1/admin/credentials", request ? { body: request } : undefined);
  },

  /** Issued Admin CLI credentials (never token material). */
  async listAdminCredentials(): Promise<AdminCredentialListResponse> {
    return json(this.baseUrl, "GET", "/v1/admin/credentials");
  },

  /** Revoke another Admin CLI credential. */
  async revokeAdminCredential(credentialId: string): Promise<void> {
    await json(this.baseUrl, "DELETE", `/v1/admin/credentials/${encodeURIComponent(credentialId)}`);
  },

  listWebhooks(signal?: AbortSignal): Promise<WebhookListResponse> {
    return json(this.baseUrl, "GET", "/v1/webhooks", { signal });
  },

  listWebhookDeliveries(signal?: AbortSignal): Promise<{ deliveries: WebhookDeliveryReceipt[] }> {
    return json(this.baseUrl, "GET", "/v1/webhook-deliveries", { signal });
  },

  testWebhook(id: string, signal?: AbortSignal): Promise<WebhookTestResponse> {
    return json(this.baseUrl, "POST", `/v1/webhooks/${encodeURIComponent(id)}/test`, { signal });
  },

  async remoteMcpStatus(signal: AbortSignal) {
    const response = await send(this.baseUrl, "GET", "/mcp", { signal });
    if (response.status === 405 && response.headers.get("Allow") === "POST") return "Enabled";
    if (response.status === 404) {
      const { code } = readErrorFields(parseJson(await response.text()));
      signal.throwIfAborted();
      if (code === "NotFound") return "Disabled";
    }
    return "Unknown";
  },
} satisfies ThisType<HubClientOptions>;
