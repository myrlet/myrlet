/**
 * Activity tab: the read-only Harness timeline, ordered by `seq`.
 *
 * `seq 0` is the exact startup prompt; `message` items are intermediate assistant
 * text; `toolCall` items carry a name, an input, an output, and a status.
 *
 * A local filter row narrows what is rendered (`All`, `Errors only`, `Tool
 * calls`) without changing what Activity means or how much was captured: it is a
 * pure view over the already-read items.
 *
 * A tool call starts as one compact row: sequence, tool name, its status, and a
 * one-line preview. Expanding the row (button, `aria-expanded`) reveals the
 * complete input and output as stored, with Copy actions for each. Expansion is
 * keyed by `seq`, so a re-read that corrects the same item — a `running` call
 * replaced in place by its completed form — keeps the row open and the focus
 * where the reader left it.
 *
 * Activity is not a verdict and never changes Task status. A tool that the
 * Harness reported as an error is labelled as that report, a call still awaiting
 * its end is `running`, and an output the Harness never emitted is stated as
 * absent instead of being inferred from the Task outcome. The Summary is shown
 * separately in the Overview, and a Result always takes precedence there.
 */

import { useCallback, useState } from "react";
import { ChevronRight, Copy } from "lucide-react";

import type { ActivityItem, TaskRecord } from "../../api/types";
import { ACTIVITY_STATUS_LABELS } from "../../format";
import type { TaskActivityState } from "../../state/useTaskActivity";

type ActivityFilter = "all" | "errors" | "toolCalls";

const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "errors", label: "Errors only" },
  { id: "toolCalls", label: "Tool calls" },
];

function matchesFilter(item: ActivityItem, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "errors":
      // The Harness's own `isError` report; never inferred from the Task state.
      return item.isError === true;
    case "toolCalls":
      return item.kind === "toolCall";
  }
}

/** Longest prompt/message preview kept inline; the full value is in the title. */
const PREVIEW_CHARS = 400;
/** Longest single-line preview for a collapsed tool-call row. */
const ROW_PREVIEW_CHARS = 90;

function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") {
    return null;
  }
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/** First non-empty line of a tool input/output, trimmed for the compact row. */
function firstLine(text: string | null | undefined): string | null {
  if (text == null) {
    return null;
  }
  const line = text
    .split(/\r?\n/)
    .map((part) => part.trim())
    .find((part) => part !== "");
  if (line === undefined) {
    return null;
  }
  return line.length > ROW_PREVIEW_CHARS ? `${line.slice(0, ROW_PREVIEW_CHARS)}…` : line;
}

function activityLabel(item: ActivityItem): string {
  switch (item.kind) {
    case "prompt":
      return "Startup prompt";
    case "message":
      return "Message";
    case "toolCall":
      return item.name ?? "Tool call";
  }
}

/** What the compact row says about a call whose output is not there. */
function missingOutputNote(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.output != null) {
    return null;
  }
  switch (item.status) {
    case "running":
      return "No output yet: the Harness has not finished this call.";
    case "completed":
      return "The Harness reported this call ended without output.";
    default:
      return "No output was captured for this call.";
  }
}

function toolStatusLabel(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.status == null) {
    return null;
  }
  return ACTIVITY_STATUS_LABELS[item.status];
}

function reportedError(item: ActivityItem): boolean {
  return item.kind === "toolCall" && item.isError === true;
}

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly onCopy: () => void;
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
function IoBlock({ label, text, onCopy }: IoBlockProps) {
  return (
    <div className="activity-io">
      <div className="activity-io-head">
        <span className="activity-io-label">{label}</span>
        <button
          type="button"
          className="button button-sm button-ghost activity-io-copy"
          onClick={onCopy}
          title={`Copy tool ${label}`}
        >
          <Copy size={11} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </div>
      <pre className="activity-io-value" tabIndex={0}>
        {text}
      </pre>
    </div>
  );
}

interface ActivityRowProps {
  readonly item: ActivityItem;
  readonly expanded: boolean;
  readonly onToggle: (seq: number) => void;
  readonly onCopyText: (label: string, text: string) => void;
}

function ActivityRow({ item, expanded, onToggle, onCopyText }: ActivityRowProps) {
  const text = preview(item.text);
  const statusLabel = toolStatusLabel(item);
  const isTool = item.kind === "toolCall";
  const bodyId = `activity-item-${item.seq}`;
  const summary = isTool ? firstLine(item.input) : null;
  const missing = missingOutputNote(item);
  const toggle = useCallback(() => onToggle(item.seq), [item.seq, onToggle]);
  const copyInput = useCallback(
    () => onCopyText(`tool ${activityLabel(item)} input`, item.input ?? ""),
    [item, onCopyText],
  );
  const copyOutput = useCallback(
    () => onCopyText(`tool ${activityLabel(item)} output`, item.output ?? ""),
    [item, onCopyText],
  );

  return (
    <li
      className="activity-row"
      data-kind={item.kind}
      data-status={item.status ?? undefined}
      data-error={item.isError === true ? "true" : undefined}
      data-expanded={isTool ? expanded : undefined}
    >
      <div className="activity-row-head">
        <span className="activity-seq mono tabular" title={`Sequence ${item.seq}`}>
          {item.seq}
        </span>
        {isTool ? (
          <button
            type="button"
            className="activity-toggle"
            aria-expanded={expanded}
            aria-controls={bodyId}
            onClick={toggle}
            title={expanded ? "Hide the full input and output" : "Show the full input and output"}
          >
            <ChevronRight size={12} aria-hidden="true" className="activity-chevron" />
            <span className="activity-kind">{activityLabel(item)}</span>
            {summary === null ? null : (
              <span className="activity-row-preview" aria-hidden="true">
                {summary}
              </span>
            )}
            <span className="visually-hidden">
              {expanded ? " — hide full input and output" : " — show full input and output"}
            </span>
          </button>
        ) : (
          <span className="activity-kind">{activityLabel(item)}</span>
        )}
        {statusLabel === null ? null : (
          <span
            className="activity-status"
            data-status={item.status ?? undefined}
            title={
              reportedError(item)
                ? "The Harness reported this tool call as an error; Activity is not a Task verdict."
                : undefined
            }
          >
            {statusLabel}
          </span>
        )}
        {reportedError(item) ? (
          <span
            className="activity-status"
            data-status="error"
            title="The Harness reported this tool call as an error; Activity is not a Task verdict."
          >
            Reported error
          </span>
        ) : null}
      </div>

      {isTool ? (
        expanded ? (
          <div className="activity-row-body" id={bodyId}>
            {item.input == null ? (
              <p className="activity-io-missing">No input was captured for this call.</p>
            ) : (
              <IoBlock label="input" text={item.input} onCopy={copyInput} />
            )}
            {item.output == null ? (
              missing === null ? null : <p className="activity-io-missing">{missing}</p>
            ) : (
              <IoBlock label="output" text={item.output} onCopy={copyOutput} />
            )}
          </div>
        ) : null
      ) : (
        text === null ? null : <p className="activity-text">{text}</p>
      )}
    </li>
  );
}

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
   * is loading instead of claiming it has nothing. `awaitingFirstPage` covers
   * the same moment for a Task whose count is not known yet; it is false when a
   * read cannot start, so this never becomes a permanent loading claim.
   */
  const pending =
    activity.loading || (activity.items.length === 0 && activity.awaitingFirstPage);
  // Expansion is keyed by `seq`, so a refresh that replaces an item in place
  // keeps the row open instead of resetting the reader's view.
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(() => new Set());
  // A local view filter over the already-read items; it never changes what
  // Activity means, only which captured rows are painted.
  const [filter, setFilter] = useState<ActivityFilter>("all");

  // A new Task is a new timeline: drop expansion and the filter from the
  // previous selection.
  const [shownTaskId, setShownTaskId] = useState(task.id);
  if (shownTaskId !== task.id) {
    setShownTaskId(task.id);
    setExpanded(new Set());
    setFilter("all");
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
  const shownItems = activity.items.filter((item) => matchesFilter(item, filter));

  return (
    <>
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
                    <span className="activity-filter-count tabular">
                      {reportedErrorCount}
                    </span>
                  ) : null}
                </button>
              ))}
            </div>
            {shownItems.length === 0 ? (
              <p className="detail-empty">
                {filter === "errors"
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
