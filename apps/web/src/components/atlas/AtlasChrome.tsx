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
}

/** Board with no cards: either nothing was submitted or the filter excludes all. */
export function AtlasEmptyBoard({
  activeStatusLabel,
  filterActive = false,
  onClearFilter,
}: AtlasEmptyBoardProps) {
  return (
    <div className="pane-empty">
      <Waypoints size={20} aria-hidden="true" />
      {activeStatusLabel !== null || filterActive ? (
        <>
          <span className="pane-empty-title">
            No Tasks match the current filter in this workspace
          </span>
          <button type="button" className="button button-sm" onClick={onClearFilter}>
            Clear filter
          </button>
        </>
      ) : (
        <>
          <span className="pane-empty-title">No Tasks in this workspace</span>
          <span>
            Choose another workspace, or submit Tasks from the Myrlet CLI or an
            enrolled agent.
          </span>
        </>
      )}
    </div>
  );
}
