/**
 * Bounded exponential reconnect backoff shared by the SSE loop and the Snapshot
 * retry. Both use the same base, cap, and attempt ceiling so a transient failure
 * recovers at one predictable cadence.
 */

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_MAX_MS = 8_000;

/** Highest attempt the backoff counts before it stops doubling. */
export const MAX_BACKOFF_ATTEMPT = 4;

/** Delay for `attempt` (1-based): 1s, 2s, 4s, then capped at 8s. */
export function backoffDelay(attempt: number): number {
  return Math.min(RECONNECT_BASE_MS * 2 ** (attempt - 1), RECONNECT_MAX_MS);
}
