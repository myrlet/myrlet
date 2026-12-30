/**
 * Snapshot refresh, read coalescing, and bounded retry.
 *
 * A Snapshot refresh is the only way stale view state is replaced. A transient
 * failure keeps the last Snapshot visible, reports `reconnecting`, and retries
 * with the same bounded backoff as the SSE loop; a rejected token ends the
 * session. Only the newest failure owns the retry timer.
 *
 * An invalidation only needs part of the selected Task read. A refresh request
 * carries the selected scope (`none`, `detail`, `full`), a Security & Trust
 * flag, and whether the Global Snapshot must be re-read; overlapping requests
 * are merged into one in-flight read plus one trailing read instead of fanning
 * out. A detail-only request re-reads the selected record directly and a
 * settings-only request re-reads just the policy, so neither pays for a
 * Snapshot read. The Snapshot flag survives merging, so a Worker/space hint
 * that shares a debounce window with an Activity hint still refreshes the
 * Snapshot. Only Snapshot reads use the bounded retry.
 */

import { useCallback, useEffect, useRef } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot } from "../api/types";
import { MAX_BACKOFF_ATTEMPT, backoffDelay } from "./backoff";
import {
  NO_REFRESH,
  mergeIntent,
  type RefreshOptions,
} from "./refreshIntent";

export type { RefreshOptions } from "./refreshIntent";

/** Default an actual refresh request; a missing scope means "full". */
function normalizeOptions(options: RefreshOptions): Required<RefreshOptions> {
  const selected = options.selected ?? "full";
  return {
    selected,
    settings: options.settings ?? false,
    snapshot: options.snapshot ?? selected === "full",
  };
}

function mergeOptions(
  current: RefreshOptions | null,
  next: RefreshOptions,
): RefreshOptions {
  // A missing pending intent is neutral, not a full refresh. Normalizing
  // `null` through `{}` would silently escalate every merge to `full`.
  const left = current === null ? NO_REFRESH : normalizeOptions(current);
  return mergeIntent(left, normalizeOptions(next));
}

export function useSnapshotRefresh({
  clientRef,
  streamOpenRef,
  failSession,
  refreshSelected,
  applySnapshot,
  loadSettings,
  setConnection,
}: {
  readonly clientRef: RefObject<HubClient | null>;
  readonly streamOpenRef: RefObject<AbortController | null>;
  readonly failSession: (client: HubClient) => void;
  readonly refreshSelected: (includeTree?: boolean) => Promise<void>;
  readonly applySnapshot: (snapshot: GlobalSnapshot) => void;
  readonly loadSettings: (client: HubClient) => Promise<void>;
  readonly setConnection: (status: "reconnecting" | "connected") => void;
}) {
  const retryTimerRef = useRef<number | null>(null);
  const refreshAttemptRef = useRef(0);
  /** Latest Snapshot refresh, so a retry timer does not need to depend on it. */
  const refreshAllRef = useRef<(options?: RefreshOptions) => Promise<void>>(
    async () => undefined,
  );
  /** One refresh loop at a time; overlapping callers merge into a trailing read. */
  const inFlightRef = useRef<HubClient | null>(null);
  const pendingOptionsRef = useRef<RefreshOptions | null>(null);
  /** Scope of the read whose failure owns the retry timer. */
  const retryOptionsRef = useRef<Required<RefreshOptions> | null>(null);

  const clearRetry = useCallback(() => {
    if (retryTimerRef.current !== null) {
      window.clearTimeout(retryTimerRef.current);
      retryTimerRef.current = null;
    }
    refreshAttemptRef.current = 0;
    retryOptionsRef.current = null;
    inFlightRef.current = null;
    pendingOptionsRef.current = null;
  }, []);

  const reloadSnapshot = useCallback(
    async (client: HubClient, opening: AbortController | null): Promise<boolean> => {
      try {
        const next = await client.getSnapshot(opening?.signal);
        if (clientRef.current !== client || opening !== streamOpenRef.current) {
          return false;
        }
        applySnapshot(next);
        refreshAttemptRef.current = 0;
        if (retryTimerRef.current !== null) {
          window.clearTimeout(retryTimerRef.current);
          retryTimerRef.current = null;
        }
        // A successful read restores "connected" only when the SSE stream is
        // provably open; the initial connect waits for `onOpen`.
        if (opening) {
          setConnection("connected");
        }
        return true;
      } catch (reloadError) {
        if (clientRef.current !== client) {
          return false;
        }
        if (reloadError instanceof HubApiError && reloadError.status === 401) {
          failSession(client);
          return false;
        }
        // The last Snapshot stays visible (never fabricated). The refresh path
        // owns the retry so the SSE loop's own reconnect does not double it.
        return false;
      }
    },
    [applySnapshot, clientRef, failSession, setConnection, streamOpenRef],
  );

  const scheduleRefreshRetry = useCallback(
    (client: HubClient) => {
      if (clientRef.current !== client) {
        return;
      }
      setConnection("reconnecting");
      refreshAttemptRef.current = Math.min(
        refreshAttemptRef.current + 1,
        MAX_BACKOFF_ATTEMPT,
      );
      const delay = backoffDelay(refreshAttemptRef.current);
      if (retryTimerRef.current !== null) {
        window.clearTimeout(retryTimerRef.current);
      }
      retryTimerRef.current = window.setTimeout(() => {
        retryTimerRef.current = null;
        if (clientRef.current !== client) {
          return;
        }
        void refreshAllRef.current(retryOptionsRef.current ?? NO_REFRESH);
      }, delay);
    },
    [clientRef, setConnection],
  );

  const refreshAll = useCallback(
    async (options: RefreshOptions = {}): Promise<void> => {
      // A successful narrow read must not discard a wider pending retry.
      const requested = mergeIntent(retryOptionsRef.current ?? NO_REFRESH, normalizeOptions(options));
      retryOptionsRef.current = null;
      const client = clientRef.current;
      if (!client) return;
      if (inFlightRef.current === client) {
        // Coalesce: one trailing read covers everything that arrived mid-flight.
        pendingOptionsRef.current = mergeOptions(pendingOptionsRef.current, requested);
        return;
      }
      inFlightRef.current = client;
      try {
        let current: Required<RefreshOptions> | null = requested;
        while (current !== null) {
          if (clientRef.current !== client) return;
          if (current.snapshot) {
            const opening = streamOpenRef.current;
            if (!(await reloadSnapshot(client, opening))) {
              if (clientRef.current === client) {
                // Include anything that queued while this read was failing.
                const retry = mergeIntent(current, nextPending() ?? NO_REFRESH);
                // A new stream already requested reconciliation. Don't delay it
                // behind the previous opening's failed or superseded read.
                if (streamOpenRef.current && opening !== streamOpenRef.current) {
                  current = retry;
                  continue;
                }
                retryOptionsRef.current = retry;
                // After a close, the SSE loop already owns the next attempt.
                if (!opening?.signal.aborted) scheduleRefreshRetry(client);
              }
              return;
            }
          }
          if (current.settings) {
            await loadSettings(client);
          }
          if (clientRef.current !== client) return;
          if (current.selected === "detail") {
            await refreshSelected(false);
          } else if (current.selected === "full") {
            await refreshSelected(true);
          }
          if (clientRef.current !== client) return;
          current = nextPending();
        }
      } finally {
        if (inFlightRef.current === client) inFlightRef.current = null;
      }

      function nextPending(): Required<RefreshOptions> | null {
        const pending = pendingOptionsRef.current;
        pendingOptionsRef.current = null;
        return pending === null ? null : normalizeOptions(pending);
      }
    },
    [clientRef, loadSettings, refreshSelected, reloadSnapshot, scheduleRefreshRetry, streamOpenRef],
  );

  useEffect(() => {
    refreshAllRef.current = refreshAll;
  }, [refreshAll]);

  useEffect(
    () => () => {
      if (retryTimerRef.current !== null) {
        window.clearTimeout(retryTimerRef.current);
        retryTimerRef.current = null;
      }
    },
    [],
  );

  return { refreshAll, clearRetry };
}
