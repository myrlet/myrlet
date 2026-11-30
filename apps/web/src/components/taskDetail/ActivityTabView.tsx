/**
 * Activity tab: the read-only Harness timeline, ordered by `seq`.
 *
 * `seq 0` is the exact startup prompt; `message` items are intermediate assistant
 * text; `toolCall` items carry a name, a bounded input/output preview, and a
 * status. Activity is not a verdict and never changes Task status. The Summary is
 * shown separately in the Overview, and a Result always takes precedence there.
 */

import type { ActivityItem, TaskRecord } from "../../api/types";
import { ACTIVITY_STATUS_LABELS } from "../../format";
import type { TaskActivityState } from "../../state/useTaskActivity";

/** Longest tool input/output preview kept inline; the full value is in the title. */
const PREVIEW_CHARS = 400;

function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") {
    return null;
  }
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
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

function ActivityRow({ item }: { readonly item: ActivityItem }) {
  const text = preview(item.text);
  const input = preview(item.input);
  const output = preview(item.output);
  return (
    <li className="activity-row" data-kind={item.kind} data-status={item.status ?? undefined}>
      <div className="activity-row-head">
        <span className="activity-seq mono tabular" title={`Sequence ${item.seq}`}>
          {item.seq}
        </span>
        <span className="activity-kind">{activityLabel(item)}</span>
        {item.kind === "toolCall" && item.status ? (
          <span className="activity-status" data-status={item.status}>
            {ACTIVITY_STATUS_LABELS[item.status]}
          </span>
        ) : null}
        {item.kind === "toolCall" && item.isError ? (
          <span className="activity-status" data-status="error">
            Error
          </span>
        ) : null}
      </div>
      {text === null ? null : <p className="activity-text">{text}</p>}
      {input === null ? null : (
        <div className="activity-io">
          <span className="activity-io-label">input</span>
          <pre className="activity-io-value" title={item.input ?? undefined}>
            {input}
          </pre>
        </div>
      )}
      {output === null ? null : (
        <div className="activity-io">
          <span className="activity-io-label">output</span>
          <pre className="activity-io-value" title={item.output ?? undefined}>
            {output}
          </pre>
        </div>
      )}
    </li>
  );
}

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
}

export function ActivityTabView({ task, activity }: ActivityTabViewProps) {
  const hasTimeline = task.activityCount > 0 || activity.items.length > 0;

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
            {activity.loading
              ? "Loading Activity…"
              : "No Activity captured. The Process executor captures none, and a Harness that emits no structured output leaves this empty."}
          </p>
        ) : activity.items.length === 0 ? (
          <p className="detail-empty">
            {activity.loading ? "Loading Activity…" : "Activity is not loaded yet."}
          </p>
        ) : (
          <ul className="activity-list" aria-label="Harness Activity timeline">
            {activity.items.map((item) => (
              <ActivityRow key={item.seq} item={item} />
            ))}
          </ul>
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
