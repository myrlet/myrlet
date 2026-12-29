/**
 * What one SSE invalidation hint can change, and how concurrent hints merge.
 *
 * Frames are invalidation hints, never state. Activity grows without changing
 * hierarchy; results and progress never change relations. `task.updated` can
 * change Task Definition fields the Tree projects (dependencies, spaceId,
 * title), so it must refresh the selected Tree as well as the record.
 * Capabilities, Spaces, and Workers never change the selected Task, but they
 * do change Snapshot facts, so their hints keep the Snapshot read.
 *
 * Another Task's Activity only changes background Snapshot counts, so those
 * hints are spaced instead of scheduling a full Snapshot read on every burst.
 */

import type { HubEventEnvelope } from "../api/types";

/** Ordinary coalescing window for a refresh intent. */
export const REFRESH_DEBOUNCE_MS = 150;

/**
 * Minimum spacing between Snapshot refreshes driven only by another Task's
 * Activity. Background telemetry still gets a trailing read, so counts settle,
 * but a busy Task cannot force every open tab to recount the global Snapshot
 * several times per second.
 */
export const BACKGROUND_ACTIVITY_REFRESH_MS = 1_000;

/** How much of the selected Task an invalidation can change. */
type SelectedRefresh = "none" | "detail" | "full";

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

/** The neutral intent when no request is pending: change nothing. */
export const NO_REFRESH: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: false,
};

/** A hint that can only change Global Snapshot facts (workers, capabilities, spaces). */
export const SNAPSHOT_ONLY: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: true,
};

const SELECTED_RANK: Readonly<Record<SelectedRefresh, number>> = {
  none: 0,
  detail: 1,
  full: 2,
};

/** The view context a hint is mapped against. */
export interface RefreshContext {
  /** The Task named by a record-scoped hint, when its payload carries one. */
  readonly taskId?: string | null;
  /** The selected Task, or `null` when no detail view is open. */
  readonly selectedTaskId?: string | null;
}

/** Map one invalidation kind to the read scope it requires. */
export function refreshIntentFor(
  kind: HubEventEnvelope["kind"],
  context: RefreshContext = {},
): Required<RefreshOptions> {
  const selected = context.taskId && context.taskId !== context.selectedTaskId ? "none" : "detail";
  switch (kind) {
    case "task.deliverable":
    case "task.archive":
      return { selected, settings: false, snapshot: false };
    case "task.activity":
    case "task.progress":
    case "task.lifecycle":
      // The Snapshot carries activityCount and derived Round stats, including on other cards.
      return { selected, settings: false, snapshot: true };
    case "settings.security_trust":
      // A second Admin can change the policy; only the policy read is affected.
      return { selected: "none", settings: true, snapshot: false };
    case "task.created":
    case "task.queued":
    case "task.finished":
    case "task.failed":
    case "task.cancelled":
    case "task.cancel_reported":
    case "task.updated":
    case "task.owner_changed":
      return { selected: "full", settings: false, snapshot: true };
    case "capability.changed":
    case "space.changed":
    case "schedule.changed":
    case "worker.paired":
    case "worker.rotated":
    case "worker.revoked":
    case "worker.approved":
    case "worker.updated":
    case "worker.inventory_reported":
    case "worker.presence":
    case "worker.pending_approval":
    case "worker.offline":
      // These change Snapshot facts (Worker presence/inventory, derived
      // capability names) even when they cannot change the selected Task.
      return SNAPSHOT_ONLY;
    case "admin.web_token_changed":
      return SNAPSHOT_ONLY;
    case "admin.credential_issued":
    case "admin.credential_revoked":
    case "inbox.attention_required":
    case "chat.owner_mentioned":
    case "resyncRequired":
      return NO_REFRESH;
    default:
      return NO_REFRESH;
  }
}

/**
 * Whether a hint is only another Task's Activity, which changes background
 * Snapshot facts (`activityCount`) without affecting the selected Task.
 */
export function isBackgroundActivityHint(
  kind: HubEventEnvelope["kind"],
  intent: Pick<RefreshOptions, "selected">,
): boolean {
  return kind === "task.activity" && intent.selected === "none";
}

/**
 * Merge two hints into the widest read they jointly require. Every flag is
 * monotonic, so a narrow hint can never hide a wider one that shares the
 * debounce window.
 */
export function mergeIntent(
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

/** Inputs for choosing the next coalesced refresh deadline. */
export interface RefreshDeadline {
  /** Current observation time on the timer clock. */
  readonly nowMs: number;
  /** Deadline of an already-armed timer, or `null` when none is pending. */
  readonly armedDeadlineMs: number | null;
  /** Whether every hint merged into the pending intent is background Activity. */
  readonly backgroundOnly: boolean;
  /** When the last background-Activity Snapshot refresh started, or `null`. */
  readonly lastBackgroundRefreshAtMs: number | null;
}

/**
 * Choose the deadline for the coalesced refresh timer.
 *
 * A background-Activity-only intent keeps at least
 * `BACKGROUND_ACTIVITY_REFRESH_MS` between Snapshot reads. Later hints never
 * push an armed deadline back, while an immediate hint pulls a throttled
 * background deadline forward to the ordinary debounce.
 */
export function nextRefreshDeadlineMs({
  nowMs,
  armedDeadlineMs,
  backgroundOnly,
  lastBackgroundRefreshAtMs,
}: RefreshDeadline): number {
  const waitMs =
    backgroundOnly && lastBackgroundRefreshAtMs !== null
      ? Math.max(
          REFRESH_DEBOUNCE_MS,
          lastBackgroundRefreshAtMs + BACKGROUND_ACTIVITY_REFRESH_MS - nowMs,
        )
      : REFRESH_DEBOUNCE_MS;
  const candidateMs = nowMs + waitMs;
  return armedDeadlineMs !== null && armedDeadlineMs <= candidateMs
    ? armedDeadlineMs
    : candidateMs;
}
