/**
 * Claim & Run tab: the claim committed by one Worker, the run record, and the latest
 * Harness Progress.
 *
 * A missing claim, run record, or Progress is stated explicitly. Cancellation is
 * relayed as the Worker reported it — `uncertain` and `unsupported` stay visible.
 * The run record's duration comes only from the Harness process's own timestamps;
 * an unfinished run states `—`, never an estimate.
 */

import type { TaskRecord } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  EXECUTOR_KIND_LABELS,
  formatDuration,
  formatRelativeTime,
  formatTimestamp,
} from "../../format";
import { IdValue } from "./fields";

export interface ClaimRunViewProps {
  readonly task: TaskRecord;
}

function TokenUsage({ task }: { readonly task: TaskRecord }) {
  const usage = task.run?.usage ?? null;
  if (usage === null) {
    return <span className="detail-value cell-empty">—</span>;
  }
  const parts: readonly { label: string; value: number | null }[] = [
    { label: "input", value: usage.inputTokens },
    { label: "output", value: usage.outputTokens },
    { label: "cache read", value: usage.cacheReadTokens },
    { label: "cache write", value: usage.cacheWriteTokens },
    { label: "reasoning", value: usage.reasoningTokens },
  ];
  const present = parts.filter((part) => part.value !== null);
  if (present.length === 0) {
    return <span className="detail-value cell-empty">—</span>;
  }
  return (
    <span className="detail-value tabular">
      {present.map((part) => `${part.label} ${part.value}`).join(" · ")}
    </span>
  );
}

export function ClaimRunTabView({ task }: ClaimRunViewProps) {
  const progress = task.progress;
  const claimed = task.claimedWorkerId !== null;
  const run = task.run;

  return (
    <>
      <section className="detail-section">
        <h3 className="detail-section-title">Claim</h3>
        {!claimed ? (
          <p className="detail-empty">
            {task.status === "dispatched"
              ? "No claim recorded yet."
              : "No Worker has claimed this Task."}
          </p>
        ) : (
          <div className="detail-grid">
            <span className="detail-label">Worker</span>
            <IdValue id={task.claimedWorkerId} />

            <span className="detail-label">Slot</span>
            <IdValue id={task.slotId} />

            <span className="detail-label">Executor</span>
            <span className="detail-value">
              {task.executorKind === null ? (
                <span className="cell-empty">—</span>
              ) : (
                EXECUTOR_KIND_LABELS[task.executorKind]
              )}
            </span>

            <span className="detail-label">Claimed</span>
            <span className="detail-value mono">
              {task.claimedAtMs === null ? (
                <span className="cell-empty">—</span>
              ) : (
                <>
                  {formatTimestamp(task.claimedAtMs)}{" "}
                  <span className="muted">({formatRelativeTime(task.claimedAtMs)})</span>
                </>
              )}
            </span>

            {task.cancelState == null ? null : (
              <>
                <span className="detail-label">Cancel</span>
                <span className="detail-value">{CANCEL_STATE_LABELS[task.cancelState]}</span>
              </>
            )}

            {task.cancelReason == null || task.cancelReason === "" ? null : (
              <>
                <span className="detail-label">Cancel reason</span>
                <span className="detail-value">{task.cancelReason}</span>
              </>
            )}
          </div>
        )}
      </section>

      <section className="detail-section">
        <h3 className="detail-section-title">Run record</h3>
        {run === null ? (
          <p className="detail-empty">
            No run record. The Process executor reports none, and a Harness that emits no
            structured output leaves this empty.
          </p>
        ) : (
          <div className="detail-grid">
            <span className="detail-label">Executor</span>
            <span className="detail-value">{EXECUTOR_KIND_LABELS[run.executorKind]}</span>

            <span className="detail-label">Model</span>
            <IdValue id={run.model} empty="— (not emitted)" />

            <span className="detail-label">Session</span>
            <IdValue id={run.sessionId} empty="— (not emitted)" />

            <span className="detail-label">Started</span>
            <span className="detail-value mono">
              {run.startedAtMs === null ? (
                <span className="cell-empty">—</span>
              ) : (
                formatTimestamp(run.startedAtMs)
              )}
            </span>

            <span className="detail-label">Ended</span>
            <span className="detail-value mono">
              {run.endedAtMs === null ? (
                <span className="cell-empty">—</span>
              ) : (
                formatTimestamp(run.endedAtMs)
              )}
            </span>

            <span className="detail-label">Duration</span>
            <span className="detail-value tabular">
              {formatDuration(run.startedAtMs, run.endedAtMs)}
            </span>

            <span className="detail-label">Tokens</span>
            <TokenUsage task={task} />
          </div>
        )}
      </section>

      <section className="detail-section">
        <h3 className="detail-section-title">Latest Progress</h3>
        {!claimed ? (
          <p className="detail-empty">No Worker has claimed this Task.</p>
        ) : progress == null ? (
          <p className="detail-empty">No Harness Progress reported yet.</p>
        ) : (
          <div className="progress-block">
            <p className="progress-block-text">{progress.text}</p>
            <div className="progress-block-meta">
              <span title={formatTimestamp(progress.firstAcceptedAtMs)}>
                Execution started: {formatRelativeTime(progress.firstAcceptedAtMs)}
              </span>
              <span title={formatTimestamp(progress.receivedAtMs)}>
                Last updated: {formatRelativeTime(progress.receivedAtMs)}
              </span>
            </div>
          </div>
        )}
      </section>
    </>
  );
}
