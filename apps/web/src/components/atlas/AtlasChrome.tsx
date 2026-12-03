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
 * Each escape appears only when it can actually change the result — `查看全部任务`
 * only from the Active perspective, `清除状态筛选` only with a status set.
 */
export function AtlasEmptyBoard({
  activeStatusLabel,
  filterActive = false,
  onClearFilter,
  onShowAll,
}: AtlasEmptyBoardProps) {
  return (
    <div className="pane-empty">
      <Waypoints size={20} aria-hidden="true" />
      {activeStatusLabel !== null || filterActive ? (
        <>
          <span className="pane-empty-title">
            没有任务符合当前筛选
          </span>
          {onShowAll === undefined ? null : (
            <button type="button" className="button button-sm" onClick={onShowAll}>
              查看全部任务
            </button>
          )}
          {activeStatusLabel === null ? null : (
            <button type="button" className="button button-sm button-ghost" onClick={onClearFilter}>
              清除状态筛选
            </button>
          )}
        </>
      ) : (
        <>
          <span className="pane-empty-title">此工作区没有任务</span>
          <span>
            Choose another workspace, or submit Tasks from the Myrlet CLI or an
            enrolled agent.
          </span>
        </>
      )}
    </div>
  );
}
