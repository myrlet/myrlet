/**
 * What one SSE invalidation hint can change, and how concurrent hints merge.
 *
 * Frames are invalidation hints, never state. Activity grows without changing
 * hierarchy; results and progress never change relations. `task.updated` can
 * change Task Definition fields the Tree projects (dependencies, spaceId,
 * title), so it must refresh the selected Tree as well as the record.
 * Capabilities, Spaces, and Workers never change the selected Task, but they
 * do change Snapshot facts, so their hints keep the Snapshot read.
 */

import type { HubEventEnvelope } from "../api/types";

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

/** The neutral intent when no request is pending: change nothing. */
export const NEUTRAL_INTENT: Required<RefreshOptions> = {
  selected: "none",
  settings: false,
  snapshot: false,
};

/** A hint that changes nothing the Web currently displays. */
export const NO_REFRESH: Required<RefreshOptions> = NEUTRAL_INTENT;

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
  /**
   * Whether a mounted view renders latest Worker metrics. A metrics-only hint
   * changes nothing else, so a closed Workers surface can skip the Snapshot
   * read while still advancing the SSE cursor. Defaults to `true` so an
   * unknown caller keeps the conservative refresh.
   */
  readonly metricsVisible?: boolean;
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
  switch (kind) {
    case "task.activity":
    case "task.deliverable":
      if (context.taskId && context.selectedTaskId && context.taskId !== context.selectedTaskId) {
        return NO_REFRESH;
      }
      // Activity items and deliverable contents never appear in Snapshot
      // summaries; the selected detail read covers them. A missing Task ID
      // falls back to the conservative read.
      return { selected: "detail", settings: false, snapshot: false };
    case "task.progress":
    case "task.cancel_reported":
      // Snapshot summaries carry `progressSummary` and `cancelState`, which the
      // List, Board, and Worker cards render, so these need the Snapshot too.
      return { selected: "detail", settings: false, snapshot: true };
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
    case "worker.metrics_reported":
      // Only the latest Worker metrics change. When no mounted view renders
      // them, the cursor still advances and a later view open requests the
      // Snapshot explicitly; a coalesced Task or Worker hint keeps its own
      // Snapshot flag through `mergeIntent`.
      return context.metricsVisible === false ? NO_REFRESH : SNAPSHOT_ONLY;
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
