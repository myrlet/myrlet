/**
 * Overview tab: the one fact that best explains where the Task currently
 * stands, then the Harness summary (Markdown, only without a Result) and the
 * Task facts that do not need the tree read — state, owner, claim, category,
 * Progress steps, prompt, routing constraints, tags, and timestamps.
 *
 * The leading fact follows the Task state without inventing anything:
 * `dispatched` leads with the latest Harness Progress (and states its absence
 * in one sentence), `held` leads with the actual unresolved prerequisites from
 * `blockedBy` and links each one, and `finished` with a Result leads with that
 * Result. The Harness summary leads the metadata grid when there is no Result.
 * The Result still always wins over the Summary, and the Summary is never
 * presented as a Result or a verdict. Every fact is rendered exactly
 * once, so no progress or result section is duplicated.
 *
 * Progress counts, percentage, and the estimate are the Hub's `progressSummary`
 * exactly as reported; the ordered steps come from the Task record. Nothing
 * here predicts remaining time or infers a step time the Harness did not report.
 */

import type { Ref } from "react";
import { Copy } from "lucide-react";

import type {
  BlockingDependency,
  ProgressSummary,
  TaskRecord,
  TaskStatus,
} from "../../api/types";
import {
  EXECUTOR_KIND_LABELS,
  STEP_STATUS_LABELS,
  formatCount,
  formatEstimate,
} from "../../format";
import { shortId } from "../../model/shortId";
import { ProgressMeter } from "../ProgressMeter";
import ResultMarkdown from "../ResultMarkdown";
import { ResultPreview } from "../ResultPreview";
import { TaskStatusBadge } from "../StatusBadge";
import { IdValue, MetaCell, TimestampValue } from "./fields";

export interface OverviewViewProps {
  readonly task: TaskRecord;
  /** Derived Progress counts and estimate from the Snapshot task summary. */
  readonly progressSummary: ProgressSummary | null;
  readonly onCopyText: (label: string, text: string) => void;
  /** Opens the full-result reader. */
  readonly onOpenReader: () => void;
  /** The `Read full result` trigger; focus returns here after closing. */
  readonly readerTriggerRef?: Ref<HTMLButtonElement>;
  /** Opens a related Task; used by the blocking-dependency list. */
  readonly onSelectTask?: (taskId: string) => void;
}

/** Order unresolved prerequisites by the state that is closer to running. */
const BLOCKING_STATUS_ORDER: Readonly<Record<TaskStatus, number>> = {
  dispatched: 0,
  queued: 1,
  held: 2,
  finished: 3,
  cancelled: 4,
};

function sortedBlocking(blockedBy: readonly BlockingDependency[]): BlockingDependency[] {
  return [...blockedBy].sort(
    (left, right) =>
      BLOCKING_STATUS_ORDER[left.status] - BLOCKING_STATUS_ORDER[right.status] ||
      left.taskId.localeCompare(right.taskId),
  );
}

export function OverviewView({
  task,
  progressSummary,
  onCopyText,
  onOpenReader,
  readerTriggerRef,
  onSelectTask,
}: OverviewViewProps) {
  const definition = task.task;
  const routing = definition.routing;
  const requiredCapabilities = routing.requiredCapabilities ?? [];
  const hasResult = task.resultMarkdown !== null;

  // A finished Task with a Result shows it before everything else; every other
  // state shows it (when present) in the supporting area below the facts.
  const resultLeads = task.status === "finished" && hasResult;
  const showsEmptyResult = task.status === "finished" && !hasResult;

  const routingChips: readonly { key: string; label: string; value: string }[] = [
    ...requiredCapabilities.map((capability) => ({
      key: `capability:${capability}`,
      label: "capability",
      value: capability,
    })),
    ...(routing.preferredWorkerId
      ? [{ key: "preferredWorkerId", label: "worker", value: routing.preferredWorkerId }]
      : []),
    ...(routing.preferredRole
      ? [{ key: "preferredRole", label: "role", value: routing.preferredRole }]
      : []),
    ...(routing.preferredExecutorKind
      ? [{ key: "preferredExecutorKind", label: "executor", value: routing.preferredExecutorKind }]
      : []),
  ];

  const resultPreview = hasResult ? (
    <ResultPreview
      markdown={task.resultMarkdown ?? ""}
      recordedAtMs={task.resultRecordedAtMs}
      onCopyText={onCopyText}
      onOpenReader={onOpenReader}
      triggerRef={readerTriggerRef}
    />
  ) : null;

  /*
   * The Harness summary is Markdown context that explains where the Task stands,
   * so it leads the metadata rather than trailing it. It is shown only when the
   * Task has no Result, and it is never presented as a Result or a verdict.
   */
  const harnessSummary =
    !hasResult && task.harnessSummary !== null ? (
      <section className="detail-section" aria-label="Harness summary">
        <div className="prompt-box-head">
          <h3 className="detail-section-title">Harness summary</h3>
          <span className="header-spacer" />
          <span className="cell-muted" title="Last assistant text captured from Harness output">
            no Result
          </span>
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={() => onCopyText("Harness summary", task.harnessSummary ?? "")}
            title="Copy the Harness summary"
          >
            <Copy size={12} aria-hidden="true" />
            <span>Copy</span>
          </button>
        </div>
        <div className="summary-box">
          <ResultMarkdown markdown={task.harnessSummary} />
        </div>
      </section>
    ) : null;

  return (
    <>
      {task.status === "dispatched" ? (
        <ProgressSection task={task} progressSummary={progressSummary} lead />
      ) : task.status === "held" ? (
        <BlockingDependencies blockedBy={task.blockedBy} onSelectTask={onSelectTask} />
      ) : resultLeads ? (
        resultPreview
      ) : null}

      {harnessSummary}

      <div
        className="meta-grid-2x2"
        style={{ display: "grid", gridTemplateColumns: "repeat(2, minmax(0, 1fr))" }}
      >
        <MetaCell label="Status">
          <TaskStatusBadge status={task.status} />
        </MetaCell>
        <MetaCell label="Owner">
          <IdValue id={task.ownerWorkerId} empty="— (no owner)" />
        </MetaCell>
        <MetaCell label="Category">
          <span className={definition.category === "" ? "cell-empty" : undefined}>
            {definition.category === "" ? "—" : definition.category}
          </span>
        </MetaCell>
        <MetaCell label="Worker">
          <IdValue id={task.claimedWorkerId} empty="— (unclaimed)" />
        </MetaCell>
      </div>

      {resultLeads ? null : resultPreview}

      {showsEmptyResult ? (
        <section className="detail-section" aria-label="Task result">
          <h3 className="detail-section-title">Result</h3>
          <p className="detail-empty">No Result was written for this Task.</p>
        </section>
      ) : null}

      {task.status === "dispatched" ? null : (
        <ProgressSection task={task} progressSummary={progressSummary} lead={false} />
      )}

      <section className="detail-section">
        <div className="prompt-box-head">
          <h3 className="detail-section-title">Prompt</h3>
          <span className="header-spacer" />
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={() => onCopyText("Prompt", definition.prompt)}
            title="Copy Prompt"
          >
            <Copy size={12} aria-hidden="true" />
            <span>Copy</span>
          </button>
        </div>
        <div className="prompt-box">
          <pre className="prompt-box-text">{definition.prompt}</pre>
        </div>
      </section>

      <section className="detail-section">
        <h3 className="detail-section-title">Routing constraints</h3>
        {routingChips.length === 0 ? (
          <p className="detail-empty">No routing constraints; any eligible Worker/Slot matches.</p>
        ) : (
          <ul className="routing-chips">
            {routingChips.map((chip) => (
              <li key={chip.key} className="tag" title={`${chip.label}: ${chip.value}`}>
                <span className="muted">{chip.label}</span>
                <span className="mono">{chip.value}</span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="detail-section">
        <h3 className="detail-section-title">Tags</h3>
        {definition.tags.length === 0 ? (
          <p className="detail-empty">No tags.</p>
        ) : (
          <ul className="routing-chips">
            {definition.tags.map((tagValue) => (
              <li key={tagValue} className="tag">
                {tagValue}
              </li>
            ))}
          </ul>
        )}
      </section>

      {task.executorKind === null ? null : (
        <section className="detail-section">
          <h3 className="detail-section-title">Execution</h3>
          <div className="detail-grid">
            <span className="detail-label">Executor</span>
            <span className="detail-value">{EXECUTOR_KIND_LABELS[task.executorKind]}</span>
            <span className="detail-label">Slot</span>
            <IdValue id={task.slotId} />
          </div>
        </section>
      )}

      <section className="detail-section">
        <h3 className="detail-section-title">Timestamps</h3>
        <div className="detail-grid">
          <span className="detail-label">Created</span>
          <TimestampValue ms={task.createdAtMs} />
          <span className="detail-label">Updated</span>
          <TimestampValue ms={task.updatedAtMs} />
          <span className="detail-label">Handling ended</span>
          <TimestampValue ms={task.finishedAtMs} />
        </div>
      </section>
    </>
  );
}

/* --------------------------------------------------------------------- */
/* Contextual leading facts                                               */
/* --------------------------------------------------------------------- */

/**
 * The latest accepted Progress. As the leading fact of a dispatched Task it is
 * always present as a section; with no report it states that in one sentence
 * rather than implying the Harness started. For every other state it is a
 * compact supporting row and is omitted entirely when there is no report.
 *
 * The counts, percentage, and estimate are the Hub's summary exactly as
 * reported; an empty step array is an explicitly reported empty plan, not an
 * absent report.
 */
function ProgressSection({
  task,
  progressSummary,
  lead,
}: {
  task: TaskRecord;
  progressSummary: ProgressSummary | null;
  lead: boolean;
}) {
  const steps = task.progress;
  if (steps === null) {
    if (!lead) {
      return null;
    }
    return (
      <section
        className="overview-progress-card"
        data-empty="true"
        aria-label="Latest Harness progress"
      >
        <div className="overview-progress-head">
          <span className="overview-progress-kicker">LATEST PROGRESS</span>
          <span className="header-spacer" />
        </div>
        <p className="overview-progress-text">No Harness Progress reported yet.</p>
      </section>
    );
  }

  const counts =
    progressSummary === null
      ? "—"
      : `${formatCount(progressSummary.resolvedSteps)}/${formatCount(progressSummary.totalSteps)}` +
        (progressSummary.percentage === null ? "" : ` · ${progressSummary.percentage}%`);
  const estimate = formatEstimate(progressSummary?.estimatedRemainingMs ?? null);

  return (
    <section
      className="overview-progress-card"
      data-compact={lead ? undefined : "true"}
      aria-label="Latest Harness progress"
    >
      <div className="overview-progress-head">
        <span className="overview-progress-kicker">LATEST PROGRESS</span>
        <span className="overview-progress-provider">Harness report</span>
        <span className="header-spacer" />
        <span
          className="overview-progress-age tabular"
          title="Resolved steps and percentage, as the Hub summarized the latest report"
        >
          {counts}
        </span>
        <span
          className="overview-progress-age tabular"
          title="Harness estimate of remaining Task time, as reported"
        >
          Est. {estimate}
        </span>
      </div>
      {/* The supplemental meter reads the same summary the counts above state;
          the ordered steps stay the detail below it. */}
      {progressSummary === null ? null : (
        <ProgressMeter summary={progressSummary} className="overview-progress-meter" />
      )}
      {steps.length === 0 ? (
        <p className="overview-progress-text">The Harness reported an empty plan.</p>
      ) : (
        <ul className="overview-progress-steps">
          {steps.map((step) => (
            <li key={step.index} data-status={step.status}>
              <span className="overview-progress-step-index tabular">{step.index}</span>
              <span className="overview-progress-step-title">{step.title}</span>
              <span className="overview-progress-step-status">
                {STEP_STATUS_LABELS[step.status]}
              </span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/**
 * Held Task: its actual unresolved prerequisites, each opening the blocking
 * Task. The ID is shown once and carries its full value in the accessible
 * name; no title is invented because the Overview has no related-Task read.
 */
function BlockingDependencies({
  blockedBy,
  onSelectTask,
}: {
  blockedBy: readonly BlockingDependency[];
  onSelectTask?: (taskId: string) => void;
}) {
  if (blockedBy.length === 0) {
    return (
      <p className="detail-empty overview-note">
        No blocking dependency is recorded for this Held Task.
      </p>
    );
  }

  const ordered = sortedBlocking(blockedBy);
  return (
    <section className="detail-section overview-blocked" aria-label="Blocking dependencies">
      <div className="prompt-box-head">
        <h3 className="detail-section-title">Blocked by</h3>
        <span className="header-spacer" />
        <span className="cell-muted">
          {ordered.length === 1 ? "1 prerequisite unfinished" : `${ordered.length} prerequisites unfinished`}
        </span>
      </div>
      <ul className="dep-list">
        {ordered.map((dependency) => (
          <li key={dependency.taskId}>
            <div className="dep-card">
              <button
                type="button"
                className="dep-card-main"
                onClick={() => onSelectTask?.(dependency.taskId)}
                disabled={onSelectTask === undefined}
                aria-label={`Open blocking Task ${dependency.taskId}`}
                title={dependency.taskId}
              >
                <span className="dep-card-title mono">{shortId(dependency.taskId)}</span>
              </button>
              <TaskStatusBadge status={dependency.status} compact />
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}
