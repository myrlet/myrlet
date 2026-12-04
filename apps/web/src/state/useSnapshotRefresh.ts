/**
 * Snapshot refresh and bounded retry.
 *
 * A Snapshot refresh is the only way stale view state is replaced. A transient
 * failure keeps the last Snapshot visible, reports `reconnecting`, and retries
 * with the same bounded backoff as the SSE loop; a rejected token ends the
 * session. Only the newest failure owns the retry timer.
 */

import { useCallback, useEffect, useRef } from "react";
import type { MutableRefObject, RefObject } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot } from "../api/types";

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_MAX_MS = 8_000;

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
  readonly streamOpenRef: MutableRefObject<boolean>;
  readonly failSession: (client: HubClient) => void;
  readonly refreshSelected: () => Promise<void>;
  readonly applySnapshot: (snapshot: GlobalSnapshot) => void;
  readonly loadSettings: (client: HubClient) => Promise<void>;
  readonly setConnection: (status: "reconnecting" | "connected") => void;
}) {
  const retryTimerRef = useRef<number | null>(null);
  const refreshAttemptRef = useRef(0);
  /** Latest Snapshot refresh, so a retry timer does not need to depend on it. */
  const refreshAllRef = useRef<() => Promise<void>>(async () => undefined);

  const clearRetry = useCallback(() => {
    if (retryTimerRef.current !== null) {
      window.clearTimeout(retryTimerRef.current);
      retryTimerRef.current = null;
    }
    refreshAttemptRef.current = 0;
  }, []);

  const reloadSnapshot = useCallback(
    async (client: HubClient): Promise<boolean> => {
      try {
        const next = await client.getSnapshot();
        if (clientRef.current !== client) {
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
        if (streamOpenRef.current) {
          setConnection("connected");
        }
        await loadSettings(client);
        return clientRef.current === client;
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
    [applySnapshot, clientRef, failSession, loadSettings, setConnection, streamOpenRef],
  );

  const scheduleRefreshRetry = useCallback(
    (client: HubClient) => {
      if (clientRef.current !== client) {
        return;
      }
      setConnection("reconnecting");
      refreshAttemptRef.current = Math.min(refreshAttemptRef.current + 1, 4);
      const delay = Math.min(
        RECONNECT_BASE_MS * 2 ** (refreshAttemptRef.current - 1),
        RECONNECT_MAX_MS,
      );
      if (retryTimerRef.current !== null) {
        window.clearTimeout(retryTimerRef.current);
      }
      retryTimerRef.current = window.setTimeout(() => {
        retryTimerRef.current = null;
        if (clientRef.current !== client) {
          return;
        }
        void refreshAllRef.current();
      }, delay);
    },
    [clientRef, setConnection],
  );

  const refreshAll = useCallback(async (): Promise<void> => {
    const client = clientRef.current;
    if (!client) {
      return;
    }
    const reloaded = await reloadSnapshot(client);
    if (!reloaded) {
      if (clientRef.current === client) {
        scheduleRefreshRetry(client);
      }
      return;
    }
    await refreshSelected();
  }, [clientRef, reloadSnapshot, refreshSelected, scheduleRefreshRetry]);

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

  return { reloadSnapshot, refreshAll, scheduleRefreshRetry, clearRetry };
}
