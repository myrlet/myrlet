/**
 * Hub session state for the Myrlet Web UI.
 *
 * Ownership rules:
 * - Appearance (`localStorage["myrlet.theme"]`) is owned by `useAppearance`;
 *   selected Task detail by `useTaskDetail`. Board layout offsets are owned by
 *   `TaskGraphView` (`localStorage["myrlet.atlas.positions"]`).
 * - This hook owns the authenticated session, Snapshot, SSE loop, and Worker
 *   commands, and composes session cleanup for the hooks above.
 * - The Web login credential (token or passphrase) is never in JavaScript. The Hub
 *   issues a separate opaque browser session in the HttpOnly `myrlet_admin` cookie,
 *   which persists across reloads and browser restarts. Restoration subscribes before
 *   the first Snapshot read; a rejected cookie simply shows the login gate.
 * - SSE frames are invalidation hints. On each hint we debounce a lightweight
 *   Snapshot refresh (plus a silent selected Task refresh) rather than trusting
 *   the frame payload as state.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type {
  SnapshotTaskSummary,
  UpdateSecurityTrustRequest,
  WorkerRecord,
} from "../api/types";
import { useCapabilities } from "./useCapabilities";
import { useSpaces } from "./useSpaces";
import { defaultBaseUrl, describeConnectionError, restoreLoginRoute } from "./sessionHelpers";
import { useSecurityTrust } from "./useSecurityTrust";
import { useTaskDetail } from "./useTaskDetail";
import { useWorkerCommands } from "./useWorkerCommands";
import { useHubLogout } from "./useHubLogout";
import { useHubStream } from "./useHubStream";

export type ConnectionStatus = "disconnected" | "connecting" | "connected" | "reconnecting";

/** Non-secret session identity; the token is intentionally not exposed. */
export interface HubSession {
  readonly baseUrl: string;
}

/**
 * Bound each restore read, even if the transport stalls while reading the response body.
 * Unmount or a newer restore aborts the shared controller; racing the abort ends this wait
 * and clears its timeout, so no timer or pending race outlives the abandoned restore.
 */
async function restoreRead<T>(request: (signal: AbortSignal) => Promise<T>, controller: AbortController) {
  const { signal } = controller;
  let timer: number | undefined;
  let onAbort: (() => void) | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = window.setTimeout(() => {
      const error = new Error("Hub request timed out.");
      controller.abort(error);
      reject(error);
    }, 10_000);
  });
  const aborted = new Promise<never>((_, reject) => {
    onAbort = () => reject(signal.reason ?? new Error("Hub request aborted."));
    if (signal.aborted) onAbort();
    else signal.addEventListener("abort", onAbort, { once: true });
  });
  try {
    return await Promise.race([request(signal), timeout, aborted]);
  } finally {
    window.clearTimeout(timer);
    if (onAbort) signal.removeEventListener("abort", onAbort);
  }
}

const EMPTY_TASKS: readonly SnapshotTaskSummary[] = [];
const EMPTY_WORKERS: readonly WorkerRecord[] = [];

/**
 * Owns the authenticated Hub session, Snapshot, SSE loop, and Worker commands.
 * Appearance and selected Task detail live in their own hooks. Mount exactly
 * once at the app root.
 */
export function useHub() {
  const [connection, setConnection] = useState<ConnectionStatus>("disconnected");
  const baseUrl = defaultBaseUrl();
  const [session, setSession] = useState<HubSession | null>(null);
  const [restoring, setRestoring] = useState(true);
  const [restoreFailed, setRestoreFailed] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const clientRef = useRef<HubClient | null>(null);
  const restoreRef = useRef<AbortController | null>(null);
  /** Unmount fences the SSE loop, whose `finally` runs after cleanup refs clear. */
  const unmountedRef = useRef(false);
  // Task detail needs the auth handler before the stream can bind its cleanup.
  const clearRejectedSession = useRef<() => void>(() => undefined);

  /**
   * Clear the session only if `client` is still the live one, so a late 401
   * from a replaced session can never sign out the current one.
   */
  const handleAuthFailure = useCallback(
    (client: HubClient) => {
      if (clientRef.current !== client) {
        return false;
      }
      clientRef.current = null;
      clearRejectedSession.current();
      setSession(null);
      setRestoring(false);
      setConnection("disconnected");
      setError("The Hub rejected the Web Admin session. Sign in again.");
      return true;
    },
    [],
  );

  const {
    resetDetail,
    refreshSelected,
    selectedIdRef,
    ...selection
  } = useTaskDetail({
    clientRef,
    hubConnected: connection === "connected",
    onAuthFailure: handleAuthFailure,
  });

  /** Session-fatal failure raised outside the detail read: clear both sides. */
  const failSession = useCallback(
    (client: HubClient) => {
      if (handleAuthFailure(client)) {
        resetDetail();
      }
    },
    [handleAuthFailure, resetDetail],
  );

  const {
    settings,
    settingsError,
    adminAuthorization,
    commitSettings,
    loadSettings,
    clearSettings,
  } = useSecurityTrust({ clientRef, failSession });
  const {
    snapshot, lastSyncedAtMs, applySnapshot, activityHint, invalidateCardsRef,
    revisions: {
      refreshRevision, accessRevision, archiveRevision, workerRevision, viewGeneration,
      capabilityRevision, spaceRevision, inboxRevision, notificationAlerts,
    },
    bumpRefreshAll, refresh, refreshAll, refreshSnapshot, clearRetry,
    subscribe, streamOpenRef, scheduleRefresh, stopStream, clearViewData,
  } = useHubStream({
    clientRef, restoreRef, unmountedRef, selectedIdRef, refreshSelected,
    loadSettings, clearSettings, failSession, setConnection,
  });
  clearRejectedSession.current = () => {
    stopStream();
    clearViewData();
  };

  const resetViewState = useCallback(() => {
    clearViewData();
    resetDetail();
  }, [clearViewData, resetDetail]);

  const disconnect = useCallback(() => {
    clientRef.current = null;
    restoreRef.current?.abort();
    stopStream();
    resetViewState();
    setSession(null);
    setConnection("disconnected");
    setError(null);
  }, [resetViewState, stopStream]);

  /** Subscribe before reading so changes during the initial request cause a trailing read. */
  const restore = useCallback(async (): Promise<boolean> => {
    restoreRef.current?.abort();
    const controller = new AbortController();
    restoreRef.current = controller;
    const client = new HubClient({ baseUrl: defaultBaseUrl() });
    clientRef.current = client;
    clearRetry();
    setRestoring(true);
    setRestoreFailed(false);
    setConnection("connecting");
    setError(null);
    try {
      await restoreRead(() => subscribe(client, controller), controller);
      if (clientRef.current !== client) return false;
      const [initial] = await Promise.all([
        restoreRead((signal) => client.getSnapshot(signal), controller),
        restoreRead((signal) => loadSettings(client, signal), controller),
      ]);
      if (clientRef.current !== client) {
        return false;
      }
      applySnapshot(initial);
      restoreLoginRoute();
      setSession({ baseUrl: client.baseUrl });
      setRestoring(false);
      setConnection(streamOpenRef.current ? "connected" : "reconnecting");
      bumpRefreshAll();
      return true;
    } catch (connectError) {
      controller.abort();
      if (clientRef.current !== client) {
        return false;
      }
      clientRef.current = null;
      resetViewState();
      setSession(null);
      setConnection("disconnected");
      setRestoring(false);
      // A missing session is the ordinary first visit, not an error.
      if (!(connectError instanceof HubApiError && connectError.status === 401)) {
        setRestoreFailed(true);
        setError(describeConnectionError(connectError));
      }
      return false;
    } finally {
      if (restoreRef.current === controller) {
        restoreRef.current = null;
        if (clientRef.current === client) scheduleRefresh();
      }
    }
  }, [applySnapshot, bumpRefreshAll, clearRetry, loadSettings, resetViewState, scheduleRefresh, streamOpenRef, subscribe]);

  const showSignIn = useCallback(() => {
    setRestoring(false);
    setRestoreFailed(false);
  }, []);

  const { logout, logoutError, logoutPending, clearLogoutError } = useHubLogout(disconnect);

  // Every page load, including the native form redirect, restores the HttpOnly session.
  useEffect(() => {
    void restore();
  }, [restore]);

  /**
   * Run one authenticated command, then refresh Snapshot and the selected Task.
   * Errors are rethrown so dialogs can display them inline.
   */
  const mutate = useCallback(
    async <T>(operation: (client: HubClient) => Promise<T>): Promise<T> => {
      const client = clientRef.current;
      if (!client) throw new Error("Not connected to a Myrlet Hub.");
      try {
        const result = await operation(client);
        // A command can change a Task, a Worker, or the policy; refresh both
        // the Snapshot and the Security & Trust read it may have touched.
        await refreshAll({ settings: true });
        return result;
      } catch (mutationError) {
        if (mutationError instanceof HubApiError && mutationError.status === 401) {
          failSession(client);
        }
        throw mutationError;
      }
    },
    [failSession, refreshAll],
  );

  const workerCommands = useWorkerCommands({
    clientRef,
    viewGeneration,
    mutate,
    failSession,
  });

  const capabilities = useCapabilities({
    clientRef,
    viewGeneration,
    failSession,
    revision: capabilityRevision,
  });

  const spaceState = useSpaces({
    clientRef,
    viewGeneration,
    failSession,
    revision: spaceRevision,
  });

  /** Merge a Security & Trust patch; the Hub echoes the stored policy. */
  const updateSecurityTrust = useCallback(
    (request: UpdateSecurityTrustRequest) =>
      mutate(async (client) => {
        const stored = await client.updateSecurityTrust(request);
        if (clientRef.current === client) commitSettings(stored);
        return stored;
      }),
    [mutate, commitSettings],
  );

  const tasks = useMemo(
    () => snapshot?.tasks ?? EMPTY_TASKS,
    [snapshot],
  );
  const workers = useMemo(
    () => snapshot?.workers ?? EMPTY_WORKERS,
    [snapshot],
  );

  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      restoreRef.current?.abort();
      clientRef.current = null;
      stopStream();
    };
  }, [stopStream]);

  return {
    connection,
    baseUrl,
    session,
    restoring,
    restoreFailed,
    showSignIn,
    error,
    restore,
    logout,
    logoutError,
    logoutPending,
    clearLogoutError,
    disconnect,

    /** The live session client, read-only for callers that page their own data. */
    clientRef,
    invalidateCardsRef,

    snapshot,
    lastSyncedAtMs,
    tasks,
    workers,
    refreshRevision,
    workerRevision,
    archiveRevision,
    accessRevision: accessRevision + refreshRevision,
    inboxRevision: inboxRevision + refreshRevision,
    spaceRevision,
    failSession,
    refresh,
    refreshSnapshot,
    /** Recent high-signal stream alerts for lightweight, actionable Toasts. */
    notificationAlerts,
    /** Latest Activity invalidation hint; `null` until the first one arrives. */
    activityHint,

    ...selection,

    enrollmentCode: workerCommands.enrollmentCode,
    issuingCode: workerCommands.issuingCode,
    createEnrollmentCode: workerCommands.createEnrollmentCode,
    rotateWorker: workerCommands.rotateWorker,
    revokeWorker: workerCommands.revokeWorker,
    approveWorker: workerCommands.approveWorker,
    updateWorker: workerCommands.updateWorker,
    fetchWorkerDetail: workerCommands.fetchWorkerDetail,
    capabilities,
    spaces: spaceState.spaces,
    spacesError: spaceState.error,
    settings,
    settingsError,
    /** Authoritative Admin authority; never infer it from `session != null`. */
    adminAuthorization,
    updateSecurityTrust,
  };
}
