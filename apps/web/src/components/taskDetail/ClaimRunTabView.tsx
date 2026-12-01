/**
 * Claim & Run tab: the claim committed by one Worker, the run record, and the
 * full ordered Harness Progress steps with the Harness's own times.
 *
 * The report-level summary (resolved counts, floor percentage, reported
 * remaining estimate) belongs to the Overview's `Latest Harness progress` card;
 * it is not repeated here. This tab keeps what the Overview does not show: the
 * claim facts, the run record (model, session, duration, token usage), and each
 * step's detail and reported start/end/estimate times.
 *
 * A missing claim, run record, or Progress is stated explicitly. Cancellation is
 * relayed as the Worker reported it — `uncertain` and `unsupported` stay visible.
 * The run record's duration comes only from the Harness process's own timestamps;
 * an unfinished run states `—`, never an estimate. Step times are the Harness's
 * own values, and an unknown one states `—`.
 */

import type { ProgressStep, TaskRecord } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  EXECUTOR_KIND_LABELS,
  STEP_STATUS_LABELS,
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

/** The Harness's own step timestamps; an unknown one is a dash, never inferred. */
function ProgressTimes({ step }: { readonly step: ProgressStep }) {
  const cell = (ms: number | null | undefined): string =>
    ms == null ? "—" : formatTimestamp(ms);
  return (
    <span className="progress-block-meta">
      <span>Start {cell(step.startedAtMs)}</span>
      <span>End {cell(step.endedAtMs)}</span>
      <span title="Harness estimate of this step's end">
        Est. end {cell(step.estimatedEndAtMs)}
      </span>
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
        <h3 className="detail-section-title">Progress steps</h3>
        {progress == null ? (
          <p className="detail-empty">No Harness Progress reported yet.</p>
        ) : (
          <div className="progress-block">
            {/* The report-level counts and estimate are the Overview's
                `Latest Harness progress` card; this tab keeps the steps and
                their Harness-reported times only. */}
            {progress.length === 0 ? (
              <p className="progress-block-text">The Harness reported an empty plan.</p>
            ) : (
              <ol className="progress-steps" aria-label="Harness progress steps">
                {progress.map((step) => (
                  <li key={step.index} data-status={step.status}>
                    <div className="progress-step-head">
                      <span className="progress-step-index tabular">{step.index}</span>
                      <span className="progress-step-title">{step.title}</span>
                      <span className="progress-step-status">
                        {STEP_STATUS_LABELS[step.status]}
                      </span>
                    </div>
                    {step.detail == null || step.detail === "" ? null : (
                      <p className="progress-step-detail">{step.detail}</p>
                    )}
                    <ProgressTimes step={step} />
                  </li>
                ))}
              </ol>
            )}
          </div>
        )}
      </section>
    </>
  );
}
