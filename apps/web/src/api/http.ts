/**
 * Shared HTTP plumbing for the Hub Admin API: URL building, JSON/error parsing,
 * and the stable `HubApiError` shape used by every call and stream.
 */

import type { ErrorResponse } from "./types";

/** The optional corrective fields a Hub error may carry. */
export interface HubApiErrorDetails {
  hint?: string;
  field?: string;
  param?: string;
  requestId?: string;
  revision?: number;
}

/** Stable failure shape for every Hub call (network failures use status `0`). */
export class HubApiError extends Error {
  readonly status: number;
  readonly code: string;
  /** Suggested remediation, when the Hub can name one. */
  readonly hint?: string;
  /** The request field the Hub rejected, when it names one. */
  readonly field?: string;
  /** The query or path parameter the Hub rejected, when it names one. */
  readonly param?: string;
  /** Correlation id, present only on a Hub `5xx` response. */
  readonly requestId?: string;
  /** Current document revision, present on `409 Conflict` document writes. */
  readonly revision?: number;

  constructor(
    status: number,
    code: string,
    message: string,
    details: HubApiErrorDetails = {},
  ) {
    super(message);
    this.name = "HubApiError";
    this.status = status;
    this.code = code;
    this.hint = details.hint;
    this.field = details.field;
    this.param = details.param;
    this.requestId = details.requestId;
    this.revision = details.revision;
  }

  /** One human-readable line adding the correction and correlation details, if present. */
  describe(): string {
    const parts = [this.message];
    if (this.hint) {
      parts.push(`hint: ${this.hint}`);
    }
    if (this.param) {
      parts.push(`param: ${this.param}`);
    } else if (this.field) {
      parts.push(`field: ${this.field}`);
    }
    if (this.requestId) {
      parts.push(`requestId: ${this.requestId}`);
    }
    return parts.join(" — ");
  }
}

export type QueryValue = string | number | boolean | null | undefined;
export type QueryParams = Record<string, QueryValue>;

/** Normalize a user-entered Hub URL: trim, drop trailing slashes, keep `""`. */
export function normalizeBaseUrl(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed === "" || trimmed === "/") {
    return "";
  }
  return trimmed.replace(/\/+$/, "");
}

export function isAbortError(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "name" in error &&
    (error as { name?: unknown }).name === "AbortError"
  );
}

export function defaultErrorCode(status: number): string {
  switch (status) {
    case 400:
      return "BadRequest";
    case 401:
      return "Unauthorized";
    case 404:
      return "NotFound";
    case 408:
      return "RequestTimeout";
    case 409:
      return "Conflict";
    case 413:
      return "PayloadTooLarge";
    case 503:
      return "ServiceUnavailable";
    default:
      return `Http${status}`;
  }
}

export function parseJson(text: string): unknown {
  const trimmed = text.trim();
  if (trimmed === "") {
    return undefined;
  }
  try {
    return JSON.parse(trimmed) as unknown;
  } catch {
    return undefined;
  }
}

export interface ErrorFields extends HubApiErrorDetails {
  code?: string;
  message?: string;
}

export function readErrorFields(value: unknown): ErrorFields {
  if (typeof value !== "object" || value === null) {
    return {};
  }
  const record = value as Partial<ErrorResponse> & Record<string, unknown>;
  return {
    code: typeof record.error === "string" ? record.error : undefined,
    message: typeof record.message === "string" ? record.message : undefined,
    hint: typeof record.hint === "string" ? record.hint : undefined,
    field: typeof record.field === "string" ? record.field : undefined,
    param: typeof record.param === "string" ? record.param : undefined,
    requestId: typeof record.requestId === "string" ? record.requestId : undefined,
    revision: typeof record.revision === "number" ? record.revision : undefined,
  };
}

/** One failure body, parsed once so CRUD and stream paths cannot drift. */
export function errorFromBody(status: number, value: unknown): HubApiError {
  const fields = readErrorFields(value);
  return new HubApiError(
    status,
    fields.code ?? defaultErrorCode(status),
    fields.message ?? `The Hub returned status ${status}.`,
    fields,
  );
}

/**
 * Credentials the browser attaches to a Hub request.
 *
 * The browser holds only the Hub-issued opaque session in the HttpOnly
 * `myrlet_admin` cookie, so every same-origin request is credentialed and no
 * credential ever enters JavaScript.
 */
export function credentialedRequest(): RequestInit {
  return { credentials: "same-origin" };
}

export function buildUrl(baseUrl: string, path: string, query?: QueryParams): string {  const base = `${baseUrl}${path}`;
  if (!query) {
    return base;
  }
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null) {
      continue;
    }
    params.set(key, String(value));
  }
  const serialized = params.toString();
  return serialized === "" ? base : `${base}?${serialized}`;
}
