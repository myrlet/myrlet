import { memo, useState, type ReactNode, type RefObject } from "react";
import { ArrowDownToLine, Activity, Search } from "lucide-react";
import { Button } from "../../shared/ui/Button";
import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { isTaskTerminal } from "../../model/taskState";
import type { ActivityFilter } from "../../model/activityFilters";
import { SearchTrail } from "../TrailAnt";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { RoundInlineSummary } from "./activity/ActivityRounds";
import { ActivityStream } from "./activity/ActivityStream";
import { ActivityToolbar } from "./activity/ActivityToolbar";
import { ActivityWaterfall } from "./activity/ActivityWaterfall";
import { useActivityTimeline } from "./activity/useActivityTimeline";

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  readonly rounds?: readonly RoundSummary[];
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number | null) => void;
  readonly initialFilter?: ActivityFilter;
  readonly focusSeq?: number | null;
  /** When set, the timeline is one Round's page and never claims a Task-wide total. */
  readonly round?: number | null;
  readonly roundBar?: ReactNode;
  readonly clientRef?: RefObject<HubClient | null>;
  /**
   * Mark items whose reported `parentSeq` is visible above them as native
   * children of that parent. Grouping is presentation only: seq order, counts,
   * cursors and expansion are unchanged.
   */
  readonly groupNative?: boolean;
}

/**
 * The timeline is the largest DOM subtree in the workbench. Memoizing the entry lets
 * unrelated workbench re-renders bail out while a stable Task, activity state and
 * callbacks are passed.
 */
export const ActivityTabView = memo(function ActivityTabView(props: ActivityTabViewProps) {
  return <ActivityTimeline key={`${props.task.id}/${props.round ?? "task"}`} {...props} />;
}, activityTabViewPropsEqual);

/** Round history hands back a fresh empty array until the first page; treat all empty lists alike. */
function activityTabViewPropsEqual(previous: ActivityTabViewProps, next: ActivityTabViewProps): boolean {
  if (previous === next) return true;
  const keys = Object.keys(next) as (keyof ActivityTabViewProps)[];
  const previousKeys = Object.keys(previous) as (keyof ActivityTabViewProps)[];
  if (keys.length !== previousKeys.length) return false;
  return keys.every((key) => {
    if (key === "rounds") {
      const a = previous.rounds ?? [];
      const b = next.rounds ?? [];
      return a === b || (a.length === 0 && b.length === 0);
    }
    return Object.is(previous[key], next[key]);
  });
}

function ActivityTimeline(props: ActivityTabViewProps) {
  const { task, activity, onCopyText, onOpenWide, round = null, roundBar, clientRef } = props;
  const roundScoped = round !== null;
  const [summaryOpen, setSummaryOpen] = useState(false);
  const {
    hasTimeline, pending, complete, onlyPlaceholdersLoaded, items, visibleItems, shownItems,
    filter, selectFilter, trimmedQuery, matchCount, viewMode, locateInStream,
    controlsRef, sentinelRef, following, jumpToLatest, offscreenNewCount,
    openSearch, searchOpen, searchField, continueSearch, setContinueSearch, toolbar, stream,
  } = useActivityTimeline(props);

  return (
    <section
      className="detail-section detail-section-inline log-stream"
      data-pinned={following || undefined}
      onKeyDown={(event) => {
        if (event.key !== "/" || event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented) return;
        const target = event.target as HTMLElement | null;
        if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable)) return;
        event.preventDefault();
        openSearch();
        searchField.current?.focus({ preventScroll: true });
      }}
    >
      <div ref={controlsRef} className="activity-controls activity-controls-unified"
        hidden={(!hasTimeline || onlyPlaceholdersLoaded) && !searchOpen && !activity.hasMore && !roundBar}>
        {roundBar && (
          <div className="flex flex-wrap items-center gap-2">
            {roundBar}
            {roundScoped && clientRef && (
              <button
                type="button"
                className="bench-copy"
                aria-label={`Plan and result for Round ${round}`}
                aria-expanded={summaryOpen}
                onClick={() => setSummaryOpen(open => !open)}
              >
                Plan &amp; result
              </button>
            )}
          </div>
        )}
        <ActivityToolbar {...toolbar} />
      </div>
      {summaryOpen && roundScoped && clientRef && (
        <RoundInlineSummary task={task} roundNumber={round} clientRef={clientRef} onCopyText={onCopyText} />
      )}
      {activity.error ? (
        <div className="alert alert-error" role="alert">
          <span>{activity.error}</span>
          <Button
            size="sm"
            onClick={() => {
              void activity.retry();
            }}
          >
            Retry
          </Button>
        </div>
      ) : null}

      {items.length === 0 ? (
        activity.error ? null : (
          <div className="activity-empty" role="status">
            <Activity size={20} aria-hidden="true" />
            <p>
              {pending || activity.loadingMore
                ? "Loading Activity…"
                : roundScoped
                  ? activity.hasMore ? `No activity for Round ${round} in loaded records.` : `No activity attributed to Round ${round}.`
                  : hasTimeline ? "Activity is not loaded yet."
                  : isTaskTerminal(task) ? "No Activity captured." : "No Activity captured yet."}
            </p>
          </div>
        )
      ) : (
        <>
          {shownItems.length === 0 ? (
            onlyPlaceholdersLoaded && !trimmedQuery ? (
              <div className="activity-empty" role="status">
                <Activity size={20} aria-hidden="true" />
                <p>
                  {activity.hasMore
                    ? "Loading Activity…"
                    : isTaskTerminal(task) ? "No Activity captured." : "No Activity captured yet."}
                </p>
              </div>
            ) : (
              <div className="activity-empty" role="status">
                {trimmedQuery ? <SearchTrail /> : <Search size={20} aria-hidden="true" />}
                {trimmedQuery && matchCount > 0 ? (
                  <>
                    <p>{`No matching ${filter}${complete ? "" : " in loaded events"}.`}</p>
                    <Button size="sm" onClick={() => {
                      selectFilter("all");
                      searchField.current?.focus({ preventScroll: true });
                    }}>
                      Show {matchCount} {matchCount === 1 ? "match" : "matches"}
                    </Button>
                  </>
                ) : (
                  <p>
                    {trimmedQuery
                      ? `No match in ${visibleItems.length} ${complete ? "" : "loaded "}${visibleItems.length === 1 ? "entry" : "entries"}.`
                      : `No ${filter === "errors" ? "reported errors" : filter === "tools" ? "tool calls" : filter === "edits" ? "edits" : "key milestones"}${complete ? "" : " in loaded events"}.`}
                  </p>
                )}
              </div>
            )
          ) : viewMode === "waterfall" ? (
            <ActivityWaterfall
              items={shownItems}
              onCopyText={onCopyText}
              onLocateInStream={locateInStream}
            />
          ) : (
            <ActivityStream {...stream} clientRef={clientRef} onCopyText={onCopyText} onOpenWide={onOpenWide} />
          )}
          {trimmedQuery !== "" && shownItems.length === 0 && activity.hasMore ? (
            <Button
              size="sm"
              aria-busy={activity.loadingMore || continueSearch ? "true" : undefined}
              disabled={activity.loadingMore || continueSearch}
              onClick={() => setContinueSearch(true)}
            >
              {activity.loadingMore || continueSearch ? "Continuing search…" : "Search more records"}
            </Button>
          ) : null}
        </>
      )}

      {activity.hasMore ? (
        <div ref={sentinelRef} className="activity-load-sentinel">
          <Button
            size="sm" className="activity-more"
            aria-busy={activity.loadingMore ? "true" : undefined}
            disabled={activity.loadingMore}
            onClick={() => {
              void activity.loadMore();
            }}
          >
            {activity.loadingMore ? "Loading…" : "Load more records"}
          </Button>
        </div>
      ) : null}
      {task.status === "running" && task.run?.endedAtMs == null && !following && offscreenNewCount > 0 && (
        <div className="activity-live-anchor">
          <button type="button" className="jump-live" onClick={jumpToLatest}>
            <ArrowDownToLine size={13} aria-hidden /> Jump to live · {offscreenNewCount}
          </button>
        </div>
      )}
    </section>
  );
}
