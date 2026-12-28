/**
 * The Hub SSE reconnect loop.
 *
 * Frames are positioned invalidation/notification hints; this module owns the
 * stream lifecycle, resume cursor `(eventSeq, epochId)`, bounded backoff, and
 * terminal-outcome dispatch. Snapshot refresh and connection presentation stay
 * with the session hook that calls it.
 */

import type { HubClient } from "../api/client";
import type { EventStreamCursor } from "../api/events";
import type { HubStreamEvent } from "../api/types";
import { MAX_BACKOFF_ATTEMPT, backoffDelay } from "./backoff";

/** An open-then-immediately-closed stream is not a stable connection. */
const STABLE_OPEN_MS = 5_000;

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
  /** `resumed` is true when this connection attempt sent `after_event` + `epoch`. */
  readonly onOpen: (resumed: boolean) => void;
  readonly onEvent: (event: HubStreamEvent) => void;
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
  let cursor: EventStreamCursor | undefined;

  while (!signal.aborted && isLive()) {
    const resumeCursor = cursor;
    let openedAtMs: number | null = null;
    const outcome = await client.openEvents(
      signal,
      {
        onOpen: () => {
          openedAtMs = Date.now();
          if (!signal.aborted && isLive()) {
            onOpen(resumeCursor !== undefined);
          }
        },
        onEvent: (event) => {
          // Advance before dispatching so a disconnect during the handler
          // resumes after this event, never replaying or skipping it.
          cursor = { eventSeq: event.eventSeq, epochId: event.epochId };
          if (isLive()) {
            onEvent(event);
          }
        },
      },
      resumeCursor,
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

    // Reset only after the stream was genuinely stable. Resetting on every
    // `onOpen` makes an open-then-close flap reconnect forever at 1 second.
    if (openedAtMs !== null && Date.now() - openedAtMs >= STABLE_OPEN_MS) {
      attempt = 0;
    }
    attempt = Math.min(attempt + 1, MAX_BACKOFF_ATTEMPT);
    const delay = backoffDelay(attempt);
    setConnection("reconnecting");
    await sleep(delay, signal);
  }
}
