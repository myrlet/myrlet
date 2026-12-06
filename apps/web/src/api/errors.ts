/**
 * Honest, verbatim error wording for Hub commands.
 *
 * A Hub command failure keeps the Hub's own message; the pairing form adds the
 * HTTP status so an operator can tell a rejected code from an unreachable Hub.
 * Nothing is retried or rewritten here.
 */

import { HubApiError } from "./http";

export function describeHubError(
  error: unknown,
  fallback = "The Hub command could not be completed.",
): string {
  if (error instanceof HubApiError) {
    return error.describe();
  }
  if (error instanceof Error) {
    return error.message;
  }
  return fallback;
}

/** Pairing-code issuance wording: `HTTP 409: …` for a rejected request. */
export function describeIssueError(error: unknown): string {
  return error instanceof HubApiError
    ? `HTTP ${error.status}: ${error.message}`
    : describeHubError(error);
}
