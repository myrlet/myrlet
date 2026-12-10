/**
 * Board chrome that is not the toolbar: the empty-board / quiet-canvas state.
 * Pure presentation; every action arrives as a callback.
 */

import { History, Waypoints } from "lucide-react";

interface AtlasEmptyBoardProps {
  readonly activeStatusLabel: string | null;
  /** A status set or query narrowed the board, even if no status is named. */
  readonly filterActive?: boolean;
  readonly onClearFilter: () => void;
  /** Present only while the Active perspective excludes the history in All. */
  readonly onShowAll?: () => void;
  /** Number of isolated terminal Tasks tucked into the bottom Standalone History Ledger. */
  readonly standaloneHistoryCount?: number;
  /** Expands the bottom Standalone History Ledger directly from the quiet canvas. */
  readonly onOpenHistory?: () => void;
}

/**
 * Board with no canvas cards:
 * - Filtered to zero -> filter recovery controls.
 * - No active/topology tasks, but standalone history exists -> calm quiet state
 *   with a direct button to open the Standalone History Ledger.
 * - Truly empty Space -> honest empty state.
 */
export function AtlasEmptyBoard({
  activeStatusLabel,
  filterActive = false,
  onClearFilter,
  onShowAll,
  standaloneHistoryCount = 0,
  onOpenHistory,
}: AtlasEmptyBoardProps) {
  if (activeStatusLabel !== null || filterActive) {
    return (
      <div className="pane-empty atlas-empty">
        <Waypoints size={20} aria-hidden="true" />
        <span className="pane-empty-title">No Tasks match the current filters</span>
        {onShowAll === undefined ? null : (
          <button type="button" className="button button-sm" onClick={onShowAll}>
            View all Tasks
          </button>
        )}
        {activeStatusLabel === null ? null : (
          <button type="button" className="button button-sm button-ghost" onClick={onClearFilter}>
            Clear status filters
          </button>
        )}
      </div>
    );
  }

  if (standaloneHistoryCount > 0) {
    return (
      <div className="pane-empty atlas-empty atlas-quiet">
        <Waypoints size={20} aria-hidden="true" />
        <span className="pane-empty-title">
          All quiet — no active tasks or dependency graphs
        </span>
        <span className="atlas-quiet-sub">
          {standaloneHistoryCount} standalone history{" "}
          {standaloneHistoryCount === 1 ? "task is" : "tasks are"} tucked below.
        </span>
        {onOpenHistory ? (
          <button
            type="button"
            className="button button-sm"
            onClick={onOpenHistory}
          >
            <History size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Open Standalone History ({standaloneHistoryCount})</span>
          </button>
        ) : null}
      </div>
    );
  }

  return (
    <div className="pane-empty atlas-empty">
      <Waypoints size={20} aria-hidden="true" />
      <span className="pane-empty-title">No Tasks in this Space</span>
      <span>
        Choose another Space, or submit Tasks from the Myrlet CLI or an enrolled
        agent.
      </span>
    </div>
  );
}
