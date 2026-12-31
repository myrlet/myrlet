import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot, HubStreamEvent } from "../api/types";
import { eventTaskId } from "./activityEvents";
import { useActivityHints } from "./useActivityHints";
import { runEventLoop } from "./eventStream";
import { useSnapshotRefresh } from "./useSnapshotRefresh";
import type { RefreshOptions } from "./useSnapshotRefresh";
import {
  isBackgroundActivityHint,
  mergeIntent,
  nextRefreshDeadlineMs,
  NO_REFRESH,
  refreshIntentFor,
  SNAPSHOT_ONLY,
} from "./refreshIntent";
import { useHubInvalidations } from "./useHubInvalidations";
import { invalidateActivity, invalidateTaskCache } from "./taskEntityCache";

/** Reconcile Snapshot and Activity reads with the live stream, including hints during restore. */
export function useHubStream({
  clientRef, restoreRef, unmountedRef, selectedIdRef, refreshSelected,
  loadSettings, clearSettings, failSession, setConnection,
}: {
  clientRef: RefObject<HubClient | null>;
  restoreRef: RefObject<AbortController | null>;
  unmountedRef: RefObject<boolean>;
  selectedIdRef: RefObject<string | null>;
  refreshSelected: (includeTree?: boolean) => Promise<void>;
  loadSettings: (client: HubClient) => Promise<void>;
  clearSettings: () => void;
  failSession: (client: HubClient) => void;
  setConnection: (status: "connected" | "reconnecting") => void;
}) {
  const [snapshot, setSnapshot] = useState<GlobalSnapshot | null>(null);
  const [lastSyncedAtMs, setLastSyncedAtMs] = useState<number | null>(null);
  const { state, resetInvalidations, bumpRefreshAll, dispatchEvent } = useHubInvalidations();
  const streamRef = useRef<AbortController | null>(null);
  const refreshTimerRef = useRef<number | null>(null);
  /** Deadline of the armed refresh timer, so an immediate hint can pull it forward. */
  const refreshDeadlineRef = useRef<number | null>(null);
  const invalidateCardsRef = useRef<((taskId: string | null) => void) | null>(null);
  /** Accumulated invalidation scope for the debounced Snapshot refresh. */
  const refreshIntentRef = useRef<Required<RefreshOptions>>(NO_REFRESH);
  /** True while every hint merged into the pending refresh is background Activity. */
  const backgroundOnlyRef = useRef(true);
  /** When the last background-Activity Snapshot refresh started. */
  const lastBackgroundRefreshAtRef = useRef<number | null>(null);
  // Publish Round corrections with the coalesced Snapshot, not during a
  // notification-only render that React may discard. null means all Tasks.
  const pendingRounds = useRef<Set<string> | null>(new Set());
  /** Snapshot reads belong to one opening, not the whole reconnect loop. */
  const streamOpenRef = useRef<AbortController | null>(null);

  const applySnapshot = useCallback((next: GlobalSnapshot) => {
    if (pendingRounds.current === null) invalidateTaskCache(clientRef.current);
    else for (const id of pendingRounds.current) invalidateTaskCache(clientRef.current, id);
    pendingRounds.current = new Set();
    setSnapshot(next);
    setLastSyncedAtMs(Date.now());
  }, [clientRef]);

  const {
    activityHint,
    noteActivityHint,
    flushActivityHint,
    noteActivityReconnect,
    resetActivityHints,
  } = useActivityHints({ selectedIdRef, unmountedRef });

  const { refreshAll, clearRetry } = useSnapshotRefresh({
    clientRef,
    streamOpenRef,
    failSession,
    refreshSelected,
    applySnapshot,
    loadSettings,
    setConnection,
  });

  const closeOpening = useCallback(() => {
    streamOpenRef.current?.abort();
    streamOpenRef.current = null;
  }, []);

  const stopStream = useCallback(() => {
    closeOpening();
    streamRef.current?.abort();
    streamRef.current = null;
    if (refreshTimerRef.current !== null) {
      window.clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
      refreshDeadlineRef.current = null;
    }
  }, [closeOpening]);

  /** Drop every non-detail fact tied to the previous Hub session. */
  const clearViewData = useCallback(() => {
    pendingRounds.current = new Set();
    clearRetry();
    refreshIntentRef.current = NO_REFRESH;
    refreshDeadlineRef.current = null;
    backgroundOnlyRef.current = true;
    lastBackgroundRefreshAtRef.current = null;
    setSnapshot(null);
    setLastSyncedAtMs(null);
    clearSettings();
    resetInvalidations();
    resetActivityHints();
  }, [clearRetry, clearSettings, resetInvalidations, resetActivityHints]);

  /** Retain hints during restore and debounce later bursts behind the first hint. */
  const scheduleRefresh = useCallback(() => {
    if (restoreRef.current) {
      return;
    }
    const intent = refreshIntentRef.current;
    if (intent.selected === "none" && !intent.settings && !intent.snapshot) {
      return;
    }
    const nowMs = Date.now();
    const deadlineMs = nextRefreshDeadlineMs({
      nowMs,
      armedDeadlineMs: refreshDeadlineRef.current,
      backgroundOnly: backgroundOnlyRef.current,
      lastBackgroundRefreshAtMs: lastBackgroundRefreshAtRef.current,
    });
    if (refreshTimerRef.current !== null) {
      if (refreshDeadlineRef.current !== null && deadlineMs >= refreshDeadlineRef.current) {
        // Later hints merge into the pending intent; they never extend its deadline.
        return;
      }
      window.clearTimeout(refreshTimerRef.current);
    }
    refreshDeadlineRef.current = deadlineMs;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      refreshDeadlineRef.current = null;
      const pending = refreshIntentRef.current;
      const backgroundOnly = backgroundOnlyRef.current;
      refreshIntentRef.current = NO_REFRESH;
      backgroundOnlyRef.current = true;
      if (backgroundOnly) lastBackgroundRefreshAtRef.current = Date.now();
      flushActivityHint();
      void refreshAll(pending);
    }, Math.max(0, deadlineMs - nowMs));
  }, [flushActivityHint, refreshAll, restoreRef]);

  const handleEvent = useCallback(
    (envelope: HubStreamEvent) => {
      dispatchEvent(envelope, selectedIdRef.current);
      if (
        envelope.kind === "inbox.changed" ||
        envelope.kind === "inbox.attention_required" ||
        envelope.kind === "chat.owner_mentioned"
      ) {
        return;
      }
      const taskId = eventTaskId(envelope);
      // Registered links, tool completions and Round results can change without advancing updatedAtMs.
      if (envelope.kind === "task.deliverable") invalidateCardsRef.current?.(taskId);
      if (envelope.kind === "task.activity" && taskId && clientRef.current) {
        invalidateActivity(clientRef.current, taskId);
      }
      if (envelope.kind === "task.lifecycle" && pendingRounds.current) {
        if (taskId) pendingRounds.current.add(taskId);
        else pendingRounds.current = null;
      }
      noteActivityHint(envelope);

      const hint = refreshIntentFor(envelope.kind, {
        taskId,
        selectedTaskId: selectedIdRef.current,
      });
      if (hint.selected !== "none" || hint.settings || hint.snapshot) {
        backgroundOnlyRef.current =
          backgroundOnlyRef.current && isBackgroundActivityHint(envelope.kind, hint);
        refreshIntentRef.current = mergeIntent(refreshIntentRef.current, hint);
        scheduleRefresh();
      }
    },
    [clientRef, dispatchEvent, noteActivityHint, scheduleRefresh, selectedIdRef],
  );

  const refreshSnapshot = useCallback(() => refreshAll(SNAPSHOT_ONLY), [refreshAll]);

  const refresh = useCallback(() => {
    if (!clientRef.current || restoreRef.current) return Promise.resolve();
    pendingRounds.current = null;
    bumpRefreshAll();
    invalidateCardsRef.current?.(null);
    noteActivityReconnect();
    return refreshAll({ selected: "full", settings: true });
  }, [bumpRefreshAll, clientRef, noteActivityReconnect, refreshAll, restoreRef]);

  useEffect(() => {
    const visible = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    document.addEventListener("visibilitychange", visible);
    return () => document.removeEventListener("visibilitychange", visible);
  }, [refresh]);

  /** Keep the subscription open while loading the initial view. A resumed
   * reconnect reconciles the visible Snapshot/detail/Activity reads; a stream
   * gap (`resyncRequired`) upgrades to the full refresh, settings, and catalog reads. */
  const subscribe = useCallback((client: HubClient, controller: AbortController) => {
    streamRef.current?.abort();
    streamRef.current = controller;
    const { signal } = controller;
    const isLive = () => clientRef.current === client && !signal.aborted;
    return new Promise<void>((resolve, reject) => {
      let opened = false;
      signal.addEventListener("abort", () => reject(signal.reason), { once: true });
      void runEventLoop({
        client, signal, isLive,
        onOpen: (resumed) => {
          streamOpenRef.current?.abort();
          streamOpenRef.current = new AbortController();
          if (!opened) {
            opened = true;
            resolve();
          } else if (restoreRef.current) {
            refreshIntentRef.current = { selected: "full", settings: true, snapshot: true };
            backgroundOnlyRef.current = false;
          } else if (resumed) {
            // A cursor-bearing reconnect replays missed frames; reconcile visible
            // reads without the full settings/catalog refresh unless resyncRequired arrives.
            noteActivityReconnect();
            void refreshAll({ selected: "detail", snapshot: true });
          } else {
            // No cursor was established before disconnect, so the Hub could not replay
            // a gap and will not emit resyncRequired; reconcile with the full refresh.
            void refresh();
          }
        },
        onEvent: (event) => {
          if (event.kind === "resyncRequired") {
            if (isLive()) void refresh();
            return;
          }
          handleEvent(event);
        },
        onClosed: () => {
          if (streamRef.current === controller) closeOpening();
        },
        onUnauthorized: () => {
          if (opened) failSession(client);
          else reject(new HubApiError(401, "Unauthorized", "Sign in to the Hub."));
        },
        setConnection,
      }).catch(reject);
    });
  }, [clientRef, closeOpening, failSession, handleEvent, noteActivityReconnect, refresh, refreshAll, restoreRef, setConnection]);

  return {
    snapshot, lastSyncedAtMs, applySnapshot, activityHint, invalidateCardsRef,
    revisions: state, bumpRefreshAll, refresh, refreshAll, refreshSnapshot, clearRetry,
    subscribe, streamOpenRef, scheduleRefresh, stopStream, clearViewData,
  };
}
