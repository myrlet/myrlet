import { FilterX, History } from "lucide-react";
import { createContext, useContext } from "react";
import type { GlobalSnapshot } from "../../api/types";
import { ALL_TASKS } from "../../model/taskSpaces";
import { Button } from "../../shared/ui/Button";

/** Only the empty board needs the scope behind a zero-card layout. */
export const AtlasEmptyScope = createContext<{
  currentSpace: string | null;
  snapshot: GlobalSnapshot | null;
  connected: boolean;
  catalogReady: boolean;
  showAllSpaces: () => void;
} | null>(null);

interface AtlasEmptyBoardProps {
  readonly activeStatusLabel: string | null;
  /** A status set or query narrowed the board, even if no status is named. */
  readonly filterActive?: boolean;
  readonly onClearFilter: () => void;
  /** Clear the current Worker and perspective along with any status filters. */
  readonly showAll: boolean;
  /** Number of isolated terminal Tasks tucked into the bottom History Ledger. */
  readonly standaloneHistoryCount?: number;
  readonly historyTitle?: string;
  /** Expands the bottom History Ledger directly from the quiet canvas. */
  readonly onOpenHistory?: () => void;
}

export function AtlasEmptyBoard({
  activeStatusLabel,
  filterActive = false,
  onClearFilter,
  showAll,
  standaloneHistoryCount = 0,
  historyTitle = "No Tasks on the canvas",
  onOpenHistory,
}: AtlasEmptyBoardProps) {
  const scope = useContext(AtlasEmptyScope);
  const snapshot = scope?.snapshot;
  if (!snapshot) {
    return (
      <div className="pane-empty atlas-empty" role="status">
        {scope?.connected ? "Loading Tasks…" : "Waiting for a Hub snapshot…"}
      </div>
    );
  }

  const partial = snapshot.tasksTruncated && (
    <span>{snapshot.tasks.length} of {snapshot.totalTasks} Tasks loaded across Spaces.</span>
  );
  if (activeStatusLabel !== null || filterActive) {
    return (
      <div className="pane-empty atlas-empty" role="status">
        <FilterX size={20} aria-hidden />
        <span className="pane-empty-title">No loaded Tasks match the current filters</span>
        {partial}
        <Button size="sm" onClick={onClearFilter}>
          {showAll ? "View all Tasks" : "Clear status filters"}
        </Button>
      </div>
    );
  }

  if (standaloneHistoryCount > 0) {
    return (
      <div className="pane-empty atlas-empty atlas-quiet" role="status">
        <History size={20} aria-hidden />
        <span className="pane-empty-title">{historyTitle}</span>
        {partial}
        {onOpenHistory ? (
          <Button size="sm" onClick={onOpenHistory}>Open History ({standaloneHistoryCount})</Button>
        ) : (
          <span>{standaloneHistoryCount} {standaloneHistoryCount === 1 ? "Task" : "Tasks"} in History</span>
        )}
      </div>
    );
  }

  const allSpaces = scope.currentSpace === ALL_TASKS;
  const unselected = scope.currentSpace === null;
  const knownEmpty = scope.connected && !snapshot.tasksTruncated && !unselected;
  let title = allSpaces ? "No Tasks in the last snapshot" : "No Tasks loaded for this Space";
  if (unselected) title = "No Space selected";
  if (knownEmpty) title = allSpaces ? "No Tasks in any Space" : "No Tasks in this Space";

  return (
    <div className="pane-empty atlas-empty" role="status">
      {!unselected && (
        <div className="atlas-empty-mark">
          {knownEmpty && scope.catalogReady && (
            <svg aria-hidden="true" width="154" height="98" viewBox="0 0 154 98" fill="none"
              stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
              <path d="M39 31v-9h9m58 0h9v9m0 36v9h-9m-58 0h-9v-9" />
              <rect x="49" y="32" width="56" height="34" rx="5" />
              <path d="M59 44h36M59 54h20" />
            </svg>
          )}
        </div>
      )}
      <span className="pane-empty-title">{title}</span>
      {partial}
      {knownEmpty && <span>Run <code>myrlet submit --help</code> for CLI options.</span>}
      {!unselected && !scope.connected && !partial && <span>The current Task count is unknown.</span>}
      {!allSpaces && <Button size="sm" onClick={scope.showAllSpaces}>View all Tasks</Button>}
    </div>
  );
}
