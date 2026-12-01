/**
 * Activity: the read-only Harness timeline, ordered by `seq`, under the run
 * telemetry bar and behind a local filter + search row.
 *
 * A local filter (`All`, `Errors only`, `Tool calls`) and the search input
 * narrow what is rendered without changing what Activity means or how much was
 * captured: both are pure views over the already-read items.
 *
 * Activity is not a verdict and never changes Task status. A tool that the
 * Harness reported as an error is labelled as that report, a call still
 * awaiting its end is `running`, and an output the Harness never emitted is
 * stated as absent instead of being inferred from the Task outcome.
 */

import { useCallback, useMemo, useState } from "react";
import { Search } from "lucide-react";

import type { TaskRecord } from "../../api/types";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { ActivityRow } from "./ActivityRow";
import { RunTelemetry } from "./RunTelemetry";
import type { ActivityFilter } from "./activityFacts";
import { ACTIVITY_FILTERS, matchesFilter, matchesSearch } from "./activityFacts";

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
}

export function ActivityTabView({ task, activity, onCopyText }: ActivityTabViewProps) {
  const hasTimeline = task.activityCount > 0 || activity.items.length > 0;
  /*
   * A captured timeline that is not read yet is pending on the first paint too:
   * `activityCount` already proves items exist, so an opened tab states that it
   * is loading instead of claiming it has nothing.
   */
  const pending =
    activity.loading || (activity.items.length === 0 && activity.awaitingFirstPage);
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(() => new Set());
  const [filter, setFilter] = useState<ActivityFilter>("all");
  const [query, setQuery] = useState("");

  // A new Task is a new timeline: drop expansion, the filter, and the search
  // from the previous selection.
  const [shownTaskId, setShownTaskId] = useState(task.id);
  if (shownTaskId !== task.id) {
    setShownTaskId(task.id);
    setExpanded(new Set());
    setFilter("all");
    setQuery("");
  }

  const toggle = useCallback((seq: number) => {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(seq)) {
        next.delete(seq);
      } else {
        next.add(seq);
      }
      return next;
    });
  }, []);

  const reportedErrorCount = activity.items.filter((item) => item.isError === true).length;
  const trimmedQuery = query.trim();
  const shownItems = useMemo(
    () =>
      activity.items.filter(
        (item) => matchesFilter(item, filter) && matchesSearch(item, trimmedQuery),
      ),
    [activity.items, filter, trimmedQuery],
  );

  return (
    <>
      <RunTelemetry key={`telemetry:${task.id}`} task={task} />

      <section className="detail-section">
        <div className="prompt-box-head">
          <h3 className="detail-section-title">Activity</h3>
          <span className="header-spacer" />
          <span className="activity-count tabular" title="Captured Activity items">
            {task.activityCount} captured
          </span>
        </div>

        {activity.error ? (
          <div className="alert alert-error" role="alert">
            <span>{activity.error}</span>
            <button
              type="button"
              className="button button-sm"
              onClick={() => {
                void activity.retry();
              }}
            >
              Retry
            </button>
          </div>
        ) : null}

        {!hasTimeline ? (
          <p className="detail-empty">
            {pending
              ? "Loading Activity…"
              : "No Activity captured. The Process executor captures none, and a Harness that emits no structured output leaves this empty."}
          </p>
        ) : activity.items.length === 0 ? (
          <p className="detail-empty">
            {pending ? "Loading Activity…" : "Activity is not loaded yet."}
          </p>
        ) : (
          <>
            <div className="activity-controls">
              <div className="activity-filter" role="group" aria-label="Filter Activity">
                {ACTIVITY_FILTERS.map((entry) => (
                  <button
                    key={entry.id}
                    type="button"
                    className="activity-filter-btn"
                    data-active={filter === entry.id}
                    aria-pressed={filter === entry.id}
                    onClick={() => setFilter(entry.id)}
                  >
                    {entry.label}
                    {entry.id === "errors" ? (
                      <span
                        className="activity-filter-count tabular"
                        data-empty={reportedErrorCount === 0 ? "true" : undefined}
                      >
                        <span className="activity-filter-dot" aria-hidden="true" />
                        {reportedErrorCount}
                      </span>
                    ) : null}
                  </button>
                ))}
              </div>
              <label className="activity-search">
                <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                <input
                  type="search"
                  className="activity-search-input"
                  placeholder="Search Activity…"
                  aria-label="Search Activity"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
            </div>
            {shownItems.length === 0 ? (
              <p className="detail-empty">
                {trimmedQuery !== ""
                  ? `No Activity matches “${trimmedQuery}”.`
                  : filter === "errors"
                    ? "No tool call was reported as an error."
                    : "No Activity of this kind was captured."}
              </p>
            ) : (
              <ul className="activity-list" aria-label="Harness Activity timeline">
                {shownItems.map((item) => (
                  <ActivityRow
                    key={item.seq}
                    item={item}
                    expanded={expanded.has(item.seq)}
                    onToggle={toggle}
                    onCopyText={onCopyText}
                  />
                ))}
              </ul>
            )}
          </>
        )}

        {activity.hasMore ? (
          <button
            type="button"
            className="button button-sm activity-more"
            aria-busy={activity.loadingMore ? "true" : undefined}
            disabled={activity.loadingMore}
            onClick={() => {
              void activity.loadMore();
            }}
          >
            {activity.loadingMore ? "Loading…" : "Load more Activity"}
          </button>
        ) : null}
      </section>
    </>
  );
}
