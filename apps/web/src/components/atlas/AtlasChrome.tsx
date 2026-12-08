/**
 * Board chrome that is not the toolbar: the empty-board state. Pure
 * presentation; every action arrives as a callback.
 */

import { Waypoints } from "lucide-react";

interface AtlasEmptyBoardProps {
  readonly activeStatusLabel: string | null;
  /** A status set or query narrowed the board, even if no status is named. */
  readonly filterActive?: boolean;
  readonly onClearFilter: () => void;
  /** Present only while the Active perspective excludes the history in All. */
  readonly onShowAll?: () => void;
}

/**
 * Board with no cards: either nothing was submitted or the filter excludes all.
 * Each escape appears only when it can actually change the result — `View all Tasks`
 * only from the Active perspective, `Clear status filters` only with a status set.
 */
export function AtlasEmptyBoard({
  activeStatusLabel,
  filterActive = false,
  onClearFilter,
  onShowAll,
}: AtlasEmptyBoardProps) {
  return (
    <div className="pane-empty atlas-empty">
      <Waypoints size={20} aria-hidden="true" />
      {activeStatusLabel !== null || filterActive ? (
        <>
          <span className="pane-empty-title">
            No Tasks match the current filters
          </span>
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
        </>
      ) : (
        <>
          <span className="pane-empty-title">No Tasks in this Space</span>
          <span>
            Choose another Space, or submit Tasks from the Myrlet CLI or an
            enrolled agent.
          </span>
        </>
      )}
    </div>
  );
}
