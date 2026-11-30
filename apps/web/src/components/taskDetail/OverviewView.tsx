/**
 * Overview tab: the current facts about the Task that do not need the tree
 * read — state, owner, claim, category, the latest Result (or, when there is
 * none, the Harness Summary), the latest Harness Progress steps, prompt,
 * routing constraints, tags, and timestamps.
 *
 * A Result always wins over the Summary; the Summary is never presented as a
 * Result or a verdict.
 */

import type { Ref } from "react";
import { Copy } from "lucide-react";

import type { TaskRecord } from "../../api/types";
import {
  EXECUTOR_KIND_LABELS,
  STEP_STATUS_LABELS,
  formatCount,
} from "../../format";
import { stepCounts } from "../../model/progress";
import { ResultPreview } from "../ResultPreview";
import { TaskStatusBadge } from "../StatusBadge";
import { IdValue, MetaCell, TimestampValue } from "./fields";

export interface OverviewViewProps {
  readonly task: TaskRecord;
  readonly onCopyText: (label: string, text: string) => void;
  /** Opens the full-result reader. */
  readonly onOpenReader: () => void;
  /** The `Read full result` trigger; focus returns here after closing. */
  readonly readerTriggerRef?: Ref<HTMLButtonElement>;
}

export function OverviewView({
  task,
  onCopyText,
  onOpenReader,
  readerTriggerRef,
}: OverviewViewProps) {
  const definition = task.task;
  const routing = definition.routing;
  const requiredCapabilities = routing.requiredCapabilities ?? [];
  const progress = task.progress;
  const counts = progress === null ? null : stepCounts(progress);
  const hasResult = task.resultMarkdown !== null;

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

  return (
    <>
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

      {hasResult ? (
        <ResultPreview
          markdown={task.resultMarkdown ?? ""}
          recordedAtMs={task.resultRecordedAtMs}
          onCopyText={onCopyText}
          onOpenReader={onOpenReader}
          triggerRef={readerTriggerRef}
        />
      ) : task.harnessSummary !== null ? (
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
            <pre className="prompt-box-text">{task.harnessSummary}</pre>
          </div>
        </section>
      ) : null}

      {progress === null ? null : (
        <section className="overview-progress-card" aria-label="Latest Harness progress">
          <div className="overview-progress-head">
            <span className="overview-progress-kicker">LATEST PROGRESS</span>
            <span className="overview-progress-provider">Harness report</span>
            <span className="header-spacer" />
            <span className="overview-progress-age tabular">
              {counts === null
                ? null
                : `${formatCount(counts.resolvedSteps)}/${formatCount(counts.totalSteps)}`}
              {counts?.percentage == null ? null : ` · ${counts.percentage}%`}
            </span>
          </div>
          {progress.length === 0 ? (
            <p className="overview-progress-text">The Harness reported an empty plan.</p>
          ) : (
            <ul className="overview-progress-steps">
              {progress.map((step) => (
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
