/**
 * Hub session state for the Myrlet Web UI.
 *
 * Ownership rules:
 * - Appearance (`localStorage["myrlet.theme"]`) is owned by `useAppearance`;
 *   selected Task detail by `useTaskDetail`. Board layout offsets are owned by
 *   `TaskGraphView` (`localStorage["myrlet.atlas.positions"]`).
 * - This hook owns the authenticated session, Snapshot, SSE loop, and Worker
 *   commands, and composes session cleanup for the hooks above.
 * - The Web Admin Token is never in JavaScript: it lives only in the Hub-set
 *   HttpOnly `myrlet_admin` cookie, which persists across reloads and browser
 *   restarts. Restoring a session is one credentialed Snapshot read; a rejected
 *   cookie simply shows the login gate.
 * - SSE frames are invalidation hints. On each hint we debounce a lightweight
 *   Snapshot refresh (plus a silent selected Task refresh) rather than trusting
 *   the frame payload as state.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type {
  GlobalSnapshot,
  HubEventEnvelope,
  SnapshotTaskSummary,
  UpdateSecurityTrustRequest,
  WorkerRecord,
} from "../api/types";
import { clearActivityCache } from "./activityRange";
import { useCapabilities } from "./useCapabilities";
import { useSpaces } from "./useSpaces";
import { useActivityHints } from "./useActivityHints";
import { runEventLoop } from "./eventStream";
import { defaultBaseUrl, describeConnectionError } from "./sessionHelpers";
import { useSecurityTrust } from "./useSecurityTrust";
import { useSnapshotRefresh } from "./useSnapshotRefresh";
import type { RefreshOptions, SelectedRefresh } from "./useSnapshotRefresh";
import { useTaskDetail } from "./useTaskDetail";
import { useWorkerCommands } from "./useWorkerCommands";

export type ConnectionStatus = "disconnected" | "connecting" | "connected" | "reconnecting";

/** Non-secret session identity; the token is intentionally not exposed. */
export interface HubSession {
  readonly baseUrl: string;
}

const REFRESH_DEBOUNCE_MS = 150;

const EMPTY_TASKS: readonly SnapshotTaskSummary[] = [];
const EMPTY_WORKERS: readonly WorkerRecord[] = [];

const NO_REFRESH: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: false,
};

/** A hint that can only change Global Snapshot facts (workers, capabilities, spaces). */
const SNAPSHOT_ONLY: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: true,
};

const SELECTED_RANK: Readonly<Record<SelectedRefresh, number>> = {
  none: 0,
  detail: 1,
  full: 2,
};

/**
 * What an SSE hint can actually invalidate.
 *
 * Frames are invalidation hints, never state. Activity grows without changing
 * hierarchy, results and progress never change relations. `task.updated` can
 * change Task Definition fields the Tree projects (dependencies, spaceId,
 * title), so it must refresh the selected Tree as well as the record.
 * Capabilities, Spaces, and Workers are not part of the selected Task tree
 * at all.
 */
function refreshIntentFor(kind: HubEventEnvelope["kind"]): Required<RefreshOptions> {
  switch (kind) {
    case "task.activity":
    case "task.deliverable":
    case "task.progress":
    case "task.cancel_reported":
      return { selected: "detail", settings: false, snapshot: false };
    case "settings.security_trust":
      // A second Admin can change the policy; only the policy read is affected.
      return { selected: "none", settings: true, snapshot: false };
    case "task.created":
    case "task.queued":
    case "task.dispatched":
    case "task.finished":
    case "task.cancelled":
    case "task.updated":
    case "task.owner_changed":
      return { selected: "full", settings: false, snapshot: true };
    case "task.archive":
    case "capability.changed":
    case "space.changed":
    case "worker.paired":
    case "worker.rotated":
    case "worker.revoked":
    case "worker.approved":
    case "worker.updated":
    case "worker.inventory_reported":
      // These change Snapshot facts (Worker presence/inventory, derived
      // capability names) even when they cannot change the selected Task.
      return SNAPSHOT_ONLY;
    case "admin.credential_revoked":
    case "admin.web_token_changed":
      return NO_REFRESH;
    default:
      return NO_REFRESH;
  }
}

function mergeIntent(
  current: Required<RefreshOptions>,
  next: Required<RefreshOptions>,
): Required<RefreshOptions> {
  return {
    selected:
      SELECTED_RANK[next.selected] > SELECTED_RANK[current.selected]
        ? next.selected
        : current.selected,
    settings: current.settings || next.settings,
    snapshot: current.snapshot || next.snapshot,
  };
}

/**
 * Owns the authenticated Hub session, Snapshot, SSE loop, and Worker commands.
 * Appearance and selected Task detail live in their own hooks. Mount exactly
 * once at the app root.
 */
export function useHub() {
  const [connection, setConnection] = useState<ConnectionStatus>("disconnected");
  const baseUrl = defaultBaseUrl();
  const [session, setSession] = useState<HubSession | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [snapshot, setSnapshot] = useState<GlobalSnapshot | null>(null);
  const [eventCursor, setEventCursor] = useState(0);
  /** Bumped whenever Worker view data must be dropped with the session. */
  const [viewGeneration, setViewGeneration] = useState(0);
  /** Bumped when a `capability.changed` hint asks for a fresh list read. */
  const [capabilityRevision, setCapabilityRevision] = useState(0);
  /** Bumped when a `space.changed` hint asks for a fresh catalog read. */
  const [spaceRevision, setSpaceRevision] = useState(0);

  const clientRef = useRef<HubClient | null>(null);
  const streamRef = useRef<AbortController | null>(null);
  const refreshTimerRef = useRef<number | null>(null);
  /** Set by `useSnapshotRefresh`; session cleanup cancels its retry timer. */
  const cancelRefreshRetryRef = useRef<() => void>(() => undefined);
  /** Set by `useSecurityTrust`; session cleanup drops the stored policy. */
  const clearSettingsRef = useRef<() => void>(() => undefined);
  /** Set by `useActivityHints`; session cleanup drops the pending hint. */
  const resetActivityHintsRef = useRef<() => void>(() => undefined);
  const cursorRef = useRef(0);
  /** Accumulated invalidation scope for the debounced Snapshot refresh. */
  const refreshIntentRef = useRef<Required<RefreshOptions>>(NO_REFRESH);
  /** Whether the SSE stream is open, so a recovered read can restore `connected`. */
  const streamOpenRef = useRef(false);
  /** Unmount fences the SSE loop, whose `finally` runs after cleanup refs clear. */
  const unmountedRef = useRef(false);

  const getClient = useCallback((): HubClient => {
    const client = clientRef.current;
    if (!client) {
      throw new Error("Not connected to a Myrlet Hub.");
    }
    return client;
  }, []);

  /** Drop every non-detail fact tied to the previous Hub session. */
  const clearViewData = useCallback(() => {
    cancelRefreshRetryRef.current();
    streamOpenRef.current = false;
    cursorRef.current = 0;
    refreshIntentRef.current = NO_REFRESH;
    setSnapshot(null);
    setEventCursor(0);
    clearSettingsRef.current();
    setCapabilityRevision(0);
    setSpaceRevision(0);
    resetActivityHintsRef.current();
    // Bearer-bearing Activity state never outlives the session.
    clearActivityCache();
    // Worker commands watch this to drop a stale enrollment code and its owner.
    setViewGeneration((generation) => generation + 1);
  }, []);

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
      streamRef.current?.abort();
      streamRef.current = null;
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
      clearViewData();
      setSession(null);
      setConnection("disconnected");
      setError("The Hub rejected the Web Admin session. Sign in again.");
      return true;
    },
    [clearViewData],
  );

  const {
    resetDetail,
    refreshSelected,
    selectedIdRef,
    ...selection
  } = useTaskDetail({
    clientRef,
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

  const resetViewState = useCallback(() => {
    clearViewData();
    resetDetail();
  }, [clearViewData, resetDetail]);

  const applySnapshot = useCallback((next: GlobalSnapshot) => {
    // A Snapshot read can race the SSE stream; the cursor never rewinds.
    const cursor = Math.max(cursorRef.current, next.eventCursor);
    cursorRef.current = cursor;
    setSnapshot(next);
    setEventCursor(cursor);
  }, []);

  const {
    activityHint,
    watchPreviewActivity,
    noteActivityHint,
    noteActivityReconnect,
    resetActivityHints,
  } = useActivityHints({ selectedIdRef, unmountedRef });
  resetActivityHintsRef.current = resetActivityHints;

  const {
    settings,
    settingsError,
    adminAuthorization,
    setSettings,
    setSettingsError,
    loadSettings,
    clearSettings,
  } = useSecurityTrust({ clientRef, failSession });
  clearSettingsRef.current = clearSettings;

  const { reloadSnapshot, refreshAll, clearRetry } = useSnapshotRefresh({
    clientRef,
    streamOpenRef,
    failSession,
    refreshSelected,
    applySnapshot,
    loadSettings,
    setConnection,
  });
  cancelRefreshRetryRef.current = clearRetry;

  const handleEvent = useCallback(
    (envelope: HubEventEnvelope) => {
      if (envelope.seq > cursorRef.current) {
        cursorRef.current = envelope.seq;
        setEventCursor(envelope.seq);
      }

      // A capability change only invalidates the list; re-read it rather than
      // trusting the payload. Everything else refreshes the Snapshot below.
      if (envelope.kind === "capability.changed") {
        setCapabilityRevision((revision) => revision + 1);
      }
      if (envelope.kind === "space.changed") {
        setSpaceRevision((revision) => revision + 1);
      }
      noteActivityHint(envelope);

      // The frame is an invalidation hint: cursor tracking and the debounced
      // Snapshot refresh below are the whole contract, no event log is kept.
      // The kind decides how much of the selected Task read is worth repeating;
      // bursts merge into one debounced refresh with the widest scope seen.
      refreshIntentRef.current = mergeIntent(
        refreshIntentRef.current,
        refreshIntentFor(envelope.kind),
      );
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
      }
      refreshTimerRef.current = window.setTimeout(() => {
        refreshTimerRef.current = null;
        const intent = refreshIntentRef.current;
        refreshIntentRef.current = NO_REFRESH;
        void refreshAll(intent);
      }, REFRESH_DEBOUNCE_MS);
    },
    [noteActivityHint, refreshAll],
  );

  const startEventStream = useCallback(
    (client: HubClient) => {
      streamRef.current?.abort();
      const controller = new AbortController();
      streamRef.current = controller;
      const isLive = () => clientRef.current === client;

      void runEventLoop({
        client,
        signal: controller.signal,
        getCursor: () => cursorRef.current,
        isLive,
        onOpen: (reconnected) => {
          streamOpenRef.current = true;
          setConnection("connected");
          // A reconnect may have missed hints while the stream was down.
          noteActivityReconnect();
          if (reconnected) {
            // Re-read the Snapshot so a refresh that failed while the stream
            // was down cannot leave stale state marked connected. A reconnect
            // may also have missed a policy change.
            void refreshAll({ settings: true });
          }
        },
        onEvent: handleEvent,
        onClosed: () => {
          if (streamRef.current === controller) {
            streamOpenRef.current = false;
          }
        },
        onUnauthorized: () => failSession(client),
        onCursorExpired: async () => (await reloadSnapshot(client)) === "applied",
        onResynced: () => {
          void refreshSelected();
        },
        setConnection: (status) => setConnection(status),
      });
    },
    [failSession, handleEvent, noteActivityReconnect, refreshAll, refreshSelected, reloadSnapshot],
  );

  const disconnect = useCallback(() => {
    clientRef.current = null;
    streamRef.current?.abort();
    streamRef.current = null;
    if (refreshTimerRef.current !== null) {
      window.clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
    }
    resetViewState();
    setSession(null);
    setConnection("disconnected");
    setError(null);
  }, [resetViewState]);

  /**
   * Restore the session the Hub's HttpOnly cookie already carries.
   *
   * The token is never in JavaScript, so a page reload reconnects by making one
   * credentialed read: a valid cookie yields the Snapshot and the workspace mounts;
   * a missing or rejected cookie leaves the login gate in place. There is no Hub
   * origin picker because the cookie is same-origin only.
   */
  const restore = useCallback(async (): Promise<boolean> => {
    const client = new HubClient({ baseUrl: defaultBaseUrl() });
    clientRef.current = client;
    setConnection("connecting");
    setError(null);
    try {
      const initial = await client.getSnapshot();
      if (clientRef.current !== client) {
        return false;
      }
      applySnapshot(initial);
      await loadSettings(client);
      if (clientRef.current !== client) {
        return false;
      }
      setSession({ baseUrl: client.baseUrl });
      startEventStream(client);
      return true;
    } catch (connectError) {
      if (clientRef.current !== client) {
        return false;
      }
      clientRef.current = null;
      resetViewState();
      setSession(null);
      setConnection("disconnected");
      // A missing session is the ordinary first visit, not an error.
      if (!(connectError instanceof HubApiError && connectError.status === 401)) {
        setError(describeConnectionError(connectError));
      }
      return false;
    }
  }, [applySnapshot, loadSettings, resetViewState, startEventStream]);

  /**
   * Finish login after the native same-origin form set the HttpOnly cookie, then
   * restore the session from it. The form itself is submitted by the browser, never
   * by application JavaScript, so the token never enters this code.
   */
  const completeLogin = useCallback(async (): Promise<boolean> => restore(), [restore]);

  /** End this browser's session: clear the cookie, then drop all session state. */
  const logout = useCallback(async () => {
    clientRef.current = null;
    streamRef.current?.abort();
    streamRef.current = null;
    if (refreshTimerRef.current !== null) {
      window.clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
    }
    resetViewState();
    setSession(null);
    setConnection("disconnected");
    setError(null);
    try {
      await fetch("/v1/auth/web/logout", { method: "POST", credentials: "same-origin" });
    } catch {
      // The local state is already gone; a failed cookie clear is retried next load.
    }
  }, [disconnect]);

  /**
   * Restore the cookie session on mount, and again after the native login form
   * redirects back. The login form reloads `/?signed-in=1`, which is this page's
   * only cross-load signal. Runs once; subsequent loads re-check the cookie.
   */
  useEffect(() => {
    const signedIn = window.location.search.includes("signed-in=1");
    if (signedIn) {
      window.history.replaceState(null, "", window.location.pathname);
    }
    void restore();
  }, [restore]);

  /**
   * Run one authenticated command, then refresh Snapshot and the selected Task.
   * Errors are rethrown so dialogs can display them inline.
   */
  const mutate = useCallback(
    async <T>(operation: (client: HubClient) => Promise<T>): Promise<T> => {
      const client = getClient();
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
    [failSession, getClient, refreshAll],
  );

  const {
    createEnrollmentCode,
    rotateWorker,
    revokeWorker,
    approveWorker,
    updateWorker,
    fetchWorkerDetail,
    enrollmentCode,
    issuingCode,
  } = useWorkerCommands({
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
    connected: connection === "connected",
  });

  /** Merge a Security & Trust patch; the Hub echoes the stored policy. */
  const updateSecurityTrust = useCallback(
    (request: UpdateSecurityTrustRequest) =>
      mutate(async (client) => {
        const stored = await client.updateSecurityTrust(request);
        if (clientRef.current === client) {
          setSettings(stored);
          setSettingsError(null);
        }
        return stored;
      }),
    [mutate],
  );

  const tasks = useMemo(
    () => snapshot?.tasks ?? EMPTY_TASKS,
    [snapshot],
  );
  const workers = useMemo(
    () => snapshot?.workers ?? EMPTY_WORKERS,
    [snapshot],
  );

  /** Manual refresh: the operator asked for the whole readable surface. */
  const refresh = useCallback(
    () => refreshAll({ selected: "full", settings: true }),
    [refreshAll],
  );

  useEffect(
    () => () => {
      unmountedRef.current = true;
      clientRef.current = null;
      streamRef.current?.abort();
      streamRef.current = null;
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
    },
    [],
  );

  return {
    connection,
    baseUrl,
    session,
    error,
    restore,
    completeLogin,
    logout,
    disconnect,

    /** The live session client, read-only for callers that page their own data. */
    clientRef,

    snapshot,
    tasks,
    workers,
    eventCursor,
    refresh,

    /** Latest Activity invalidation hint; `null` until the first one arrives. */
    activityHint,
    watchPreviewActivity,

    ...selection,

    enrollmentCode,
    issuingCode,
    createEnrollmentCode,
    rotateWorker,
    revokeWorker,
    approveWorker,
    updateWorker,
    fetchWorkerDetail,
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
