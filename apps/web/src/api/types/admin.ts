import type { SpaceId, TaskId, WorkerId } from "./ids";

/** The one Hub-wide Security & Trust policy. */
export interface SecurityTrustSettings {
  requireWorkerApproval: boolean;
}

/** `PATCH /v1/settings/security-trust` request; omitted fields retain their values. */
export interface UpdateSecurityTrustRequest {
  requireWorkerApproval?: boolean;
}

export type ApiCredentialTier = "admin" | "owner" | "readonly";

/** `POST /v1/admin/credentials` request body; both fields are optional. */
export interface IssueAdminCredentialRequest {
  tier?: ApiCredentialTier;
  label?: string;
}

/** One newly issued per-device CLI/API credential; the secret is returned once. */
export interface IssueAdminCredentialResponse {
  credentialId: string;
  credential: string;
  tier?: ApiCredentialTier;
  label?: string | null;
}

/** One issued CLI/API credential; never carries token material. */
export interface AdminCredentialSummary {
  credentialId: string;
  tier?: ApiCredentialTier;
  label?: string | null;
  createdAtMs: number;
}

export interface AdminCredentialListResponse {
  credentials: AdminCredentialSummary[];
  currentCredentialId?: string | null;
}

type WebhookSource = "static" | "dynamic";

export interface WebhookRecord {
  id: string;
  url: string;
  events: string[];
  spaceId: SpaceId | null;
  taskId: TaskId | null;
  workerId: WorkerId | null;
  enabled: boolean;
  hasSecret: boolean;
  hasBearerToken: boolean;
  headerNames: string[];
  source: WebhookSource;
  createdAtMs: number | null;
  updatedAtMs: number | null;
}

export interface WebhookListResponse {
  webhooks: WebhookRecord[];
}

export interface WebhookTestResponse {
  webhookId: string;
  eventId: string;
  statusCode: number | null;
  latencyMs: number;
  error: string | null;
}

export interface WebhookDeliveryReceipt extends WebhookTestResponse {
  eventType: string;
  attempts: number;
  timestampMs: number;
}
