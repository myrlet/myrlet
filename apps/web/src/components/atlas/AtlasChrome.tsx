/**
 * Board chrome that is not the toolbar: the empty-board state and the zoom
 * cluster. Pure presentation; every action arrives as a callback.
 */

import { Minus, Plus, Waypoints } from "lucide-react";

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
            No Tasks match the current filter in this category
          </span>
          <button type="button" className="button button-sm" onClick={onClearFilter}>
            Clear filter
          </button>
        </>
      ) : (
        <>
          <span className="pane-empty-title">No Tasks in this category</span>
          <span>
            Choose another category, or submit Tasks from the Myrlet CLI or an
            enrolled agent.
          </span>
        </>
      )}
    </div>
  );
}

interface AtlasZoomProps {
  readonly scale: number;
  readonly zoomPercent: number;
  readonly minScale: number;
  readonly maxScale: number;
  readonly zoomFactor: number;
  readonly onZoomTo: (resolve: (scale: number) => number) => void;
  readonly onResetZoom: () => void;
}

export function AtlasZoom({
  scale,
  zoomPercent,
  minScale,
  maxScale,
  zoomFactor,
  onZoomTo,
  onResetZoom,
}: AtlasZoomProps) {
  return (
    <div className="atlas-zoom">
      <button
        type="button" className="atlas-zoom-btn" onClick={() => onZoomTo((current) => current / zoomFactor)}
        disabled={scale <= minScale + 0.001} aria-label="Zoom out" title="Zoom out"
      >
        <Minus size={13} aria-hidden="true" />
      </button>
      <button
        type="button" className="atlas-zoom-value tabular" onClick={onResetZoom}
        aria-label={`Zoom ${zoomPercent}% — reset to 100%`} title="Reset zoom to 100%"
      >
        {zoomPercent}%
      </button>
      <button
        type="button" className="atlas-zoom-btn" onClick={() => onZoomTo((current) => current * zoomFactor)}
        disabled={scale >= maxScale - 0.001} aria-label="Zoom in" title="Zoom in"
      >
        <Plus size={13} aria-hidden="true" />
      </button>
    </div>
  );
}
