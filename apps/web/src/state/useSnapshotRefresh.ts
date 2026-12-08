/**
 * Snapshot refresh, read coalescing, and bounded retry.
 *
 * A Snapshot refresh is the only way stale view state is replaced. A transient
 * failure keeps the last Snapshot visible, reports `reconnecting`, and retries
 * with the same bounded backoff as the SSE loop; a rejected token ends the
 * session. Only the newest failure owns the retry timer.
 *
 * Two reads can overlap: the SSE debounce, a manual refresh, a command's
 * refresh, and a reconnect can all ask at once. Every Snapshot read carries a
 * start order, so an older response that resolves last is discarded rather
 * than replacing newer content while the event cursor stays ahead.
 *
 * An invalidation only needs part of the selected Task read. A refresh request
 * carries the selected scope (`none`, `detail`, `full`), a Security & Trust
 * flag, and whether the Global Snapshot must be re-read; overlapping requests
 * are merged into one in-flight read plus one trailing read instead of fanning
 * out. A detail-only request re-reads the selected record directly and a
 * settings-only request re-reads just the policy, so neither pays for a
 * Snapshot read. The Snapshot flag survives merging, so a Worker/space hint
 * that shares a debounce window with an Activity hint still refreshes the
 * Snapshot. Only Snapshot reads keep the start-order/stale-response rule and
 * the bounded retry.
 */

import { useCallback, useEffect, useRef } from "react";
import type { MutableRefObject, RefObject } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot } from "../api/types";

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_MAX_MS = 8_000;

/** How much of the selected Task an invalidation can change. */
export type SelectedRefresh = "none" | "detail" | "full";

export interface RefreshOptions {
  /** Selected Task read scope; defaults to `full` (record plus root tree). */
  readonly selected?: SelectedRefresh;
  /** Re-read the Security & Trust policy (manual refresh, command, reconnect). */
  readonly settings?: boolean;
  /**
   * Re-read the Global Snapshot. A `full` selected read always implies this; a
   * detail-only or settings-only invalidation does not. The flag survives merging,
   * so a Worker/space/capability hint that arrives in the same debounce window as
   * an Activity hint is not swallowed by the narrower selected read.
   */
  readonly snapshot?: boolean;
}

const SELECTED_RANK: Readonly<Record<SelectedRefresh, number>> = {
  none: 0,
  detail: 1,
  full: 2,
};

/** The neutral intent when no request is pending: change nothing. */
const NEUTRAL_INTENT: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: false,
};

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
  const left = current === null ? NEUTRAL_INTENT : normalizeOptions(current);
  const right = normalizeOptions(next);
  return {
    selected:
      SELECTED_RANK[right.selected] > SELECTED_RANK[left.selected]
        ? right.selected
        : left.selected,
    settings: left.settings || right.settings,
    snapshot: left.snapshot || right.snapshot,
  };
}

/** Outcome of one Snapshot read. `stale` means a newer read already committed. */
type SnapshotReload = "applied" | "stale" | "failed";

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
  /** Start order of every Snapshot read, so an older response cannot commit late. */
  const readSeqRef = useRef(0);
  /** Highest read start order that has committed. */
  const committedSeqRef = useRef(0);
  /** One refresh loop at a time; overlapping callers merge into a trailing read. */
  const inFlightRef = useRef(false);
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
    readSeqRef.current = 0;
    committedSeqRef.current = 0;
    pendingOptionsRef.current = null;
  }, []);

  const reloadSnapshot = useCallback(
    async (client: HubClient): Promise<SnapshotReload> => {
      const readSeq = ++readSeqRef.current;
      try {
        const next = await client.getSnapshot();
        if (clientRef.current !== client) {
          return "failed";
        }
        // A newer read already committed; this response describes older state.
        if (readSeq < committedSeqRef.current) {
          return "stale";
        }
        committedSeqRef.current = readSeq;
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
        return "applied";
      } catch (reloadError) {
        if (clientRef.current !== client) {
          return "failed";
        }
        if (reloadError instanceof HubApiError && reloadError.status === 401) {
          failSession(client);
          return "failed";
        }
        // The last Snapshot stays visible (never fabricated). The refresh path
        // owns the retry so the SSE loop's own reconnect does not double it.
        return "failed";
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
        void refreshAllRef.current(retryOptionsRef.current ?? NEUTRAL_INTENT);
      }, delay);
    },
    [clientRef, setConnection],
  );

  const refreshAll = useCallback(
    async (options: RefreshOptions = {}): Promise<void> => {
      const requested = normalizeOptions(options);
      if (inFlightRef.current) {
        // Coalesce: one trailing read covers everything that arrived mid-flight.
        pendingOptionsRef.current = mergeOptions(pendingOptionsRef.current, requested);
        return;
      }
      inFlightRef.current = true;
      try {
        let current: Required<RefreshOptions> | null = requested;
        while (current !== null) {
          const client = clientRef.current;
          if (!client) {
            return;
          }
          // A detail-only invalidation cannot change the Snapshot, and a
          // settings-only one cannot change any Task. Reading the Snapshot on
          // those paths would serialize them behind an unrelated read and let
          // an older Snapshot response win the stale-order race for nothing.
          // `snapshot` survives merging, so a Worker/space/capability hint in
          // the same window still gets its Snapshot read.
          if (current.snapshot) {
            // The Snapshot read keeps its start order and stale-response rule.
            const outcome = await reloadSnapshot(client);
            if (outcome === "failed") {
              if (clientRef.current === client) {
                // Include anything that queued while this read was failing.
                retryOptionsRef.current = normalizeOptions(
                  mergeOptions(current, pendingOptionsRef.current ?? NEUTRAL_INTENT),
                );
                pendingOptionsRef.current = null;
                scheduleRefreshRetry(client);
              }
              return;
            }
            if (outcome !== "applied") {
              current = nextPending();
              continue;
            }
          }
          if (current.settings) {
            await loadSettings(client);
          }
          if (current.selected === "detail") {
            await refreshSelected(false);
          } else if (current.selected === "full") {
            await refreshSelected(true);
          }
          current = nextPending();
          continue;
        }
      } finally {
        inFlightRef.current = false;
      }

      function nextPending(): Required<RefreshOptions> | null {
        const pending = pendingOptionsRef.current;
        pendingOptionsRef.current = null;
        return pending === null ? null : normalizeOptions(pending);
      }
    },
    [clientRef, loadSettings, refreshSelected, reloadSnapshot, scheduleRefreshRetry],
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

  return { reloadSnapshot, refreshAll, scheduleRefreshRetry, clearRetry };
}
