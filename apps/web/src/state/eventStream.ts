/**
 * The Hub SSE reconnect loop.
 *
 * Frames are invalidation hints; this module owns only the stream lifecycle,
 * bounded backoff, and the terminal-outcome dispatch. Snapshot refresh and
 * connection presentation stay with the session hook that calls it.
 */

import type { HubClient } from "../api/client";
import type { HubEventEnvelope } from "../api/types";
import { MAX_BACKOFF_ATTEMPT, backoffDelay } from "./backoff";

/** Abortable delay used by the bounded reconnect backoff. */
function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal.aborted) {
      resolve();
      return;
    }
    let timer = 0;
    const finish = (): void => {
      window.clearTimeout(timer);
      signal.removeEventListener("abort", finish);
      resolve();
    };
    timer = window.setTimeout(finish, ms);
    signal.addEventListener("abort", finish, { once: true });
  });
}

export interface EventLoopOptions {
  readonly client: HubClient;
  readonly signal: AbortSignal;
  readonly isLive: () => boolean;
  readonly onOpen: () => void;
  readonly onEvent: (event: HubEventEnvelope) => void;
  /** The stream stopped; the caller may clear its "open" ref. */
  readonly onClosed?: () => void;
  readonly onUnauthorized: () => void;
  readonly setConnection: (status: "reconnecting") => void;
}

/** Run until aborted, unauthorized, or the session is replaced. */
export async function runEventLoop({
  client,
  signal,
  isLive,
  onOpen,
  onEvent,
  onClosed,
  onUnauthorized,
  setConnection,
}: EventLoopOptions): Promise<void> {
  let attempt = 0;

  while (!signal.aborted && isLive()) {
    const outcome = await client.openEvents(
      signal,
      {
        onOpen: () => {
          attempt = 0;
          if (!signal.aborted && isLive()) {
            onOpen();
          }
        },
        onEvent: (envelope) => {
          if (isLive()) {
            onEvent(envelope);
          }
        },
      },
    );

    onClosed?.();

    if (signal.aborted || !isLive()) {
      return;
    }

    if (outcome === "unauthorized") {
      onUnauthorized();
      return;
    }
    if (outcome === "aborted") {
      return;
    }

    attempt = Math.min(attempt + 1, MAX_BACKOFF_ATTEMPT);
    const delay = backoffDelay(attempt);
    setConnection("reconnecting");
    await sleep(delay, signal);
  }
}
