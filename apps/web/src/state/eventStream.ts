/**
 * The Hub SSE reconnect loop.
 *
 * Frames are invalidation hints; this module owns only the stream lifecycle,
 * bounded backoff, and the terminal-outcome dispatch. Snapshot refresh and
 * connection presentation stay with the session hook that calls it.
 */

import type { HubClient } from "../api/client";
import type { HubEventEnvelope } from "../api/types";

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_MAX_MS = 8_000;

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
  readonly getCursor: () => number;
  readonly isLive: () => boolean;
  readonly onOpen: (reconnected: boolean) => void;
  readonly onEvent: (event: HubEventEnvelope) => void;
  /** The stream stopped; the caller may clear its "open" ref. */
  readonly onClosed?: () => void;
  readonly onUnauthorized: () => void;
  /** Re-read the Snapshot after `410 CursorExpired`; `true` reopens immediately. */
  readonly onCursorExpired: () => Promise<boolean>;
  readonly onResynced: () => void;
  readonly setConnection: (status: "reconnecting") => void;
}

/** Run until aborted, unauthorized, or the session is replaced. */
export async function runEventLoop({
  client,
  signal,
  getCursor,
  isLive,
  onOpen,
  onEvent,
  onClosed,
  onUnauthorized,
  onCursorExpired,
  onResynced,
  setConnection,
}: EventLoopOptions): Promise<void> {
  let attempt = 0;

  while (!signal.aborted && isLive()) {
    const cursor = getCursor();
    const outcome = await client.openEvents(
      cursor > 0 ? cursor : null,
      signal,
      {
        onOpen: () => {
          const reconnected = attempt > 0;
          attempt = 0;
          if (!signal.aborted && isLive()) {
            onOpen(reconnected);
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

    if (outcome === "cursor_expired") {
      attempt = 0;
      setConnection("reconnecting");
      const reloaded = await onCursorExpired();
      if (signal.aborted || !isLive()) {
        return;
      }
      if (reloaded) {
        onResynced();
        // Reopen SSE from the fresh cursor; `onOpen` marks connected.
        continue;
      }
    }

    attempt = Math.min(attempt + 1, 4);
    const delay = Math.min(
      RECONNECT_BASE_MS * 2 ** (attempt - 1),
      RECONNECT_MAX_MS,
    );
    setConnection("reconnecting");
    await sleep(delay, signal);
  }
}
