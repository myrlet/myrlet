/**
 * Overview lead fact: the first, source-labeled fact an operator reads.
 *
 * The content comes from `buildTaskLeadFact`; this component only presents it
 * and wires the existing report reader and Activity tab. A timestamp is shown
 * only when the source actually carries one, and a Result action is offered
 * only when the Task has recorded Result Markdown to open.
 */

import { Activity, ArrowUpRight } from "lucide-react";

import type { TaskRecord } from "../../api/types";
import { formatRelativeTime, formatTimestamp } from "../../format";
import type { TaskLeadFact } from "../../model/taskLeadFact";

export interface LeadFactProps {
  readonly task: TaskRecord;
  readonly fact: TaskLeadFact;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  /** Switches to the existing Activity tab; absent in the expanded workbench. */
  readonly onOpenActivity?: () => void;
}

export function LeadFact({ task, fact, onOpenReport, onOpenActivity }: LeadFactProps) {
  const timestamp =
    fact.timestampMs === null || fact.timestampLabel === null
      ? null
      : {
          text: `${fact.timestampLabel} ${formatRelativeTime(fact.timestampMs)}`,
          title: formatTimestamp(fact.timestampMs),
        };
  const canOpenResult = fact.kind === "result" && task.resultMarkdown !== null;
  const canOpenSummary = fact.kind === "summary" && task.harnessSummary !== null;
  const canOpenActivity = onOpenActivity !== undefined && task.activityCount > 0;

  return (
    <section
      className="overview-lead"
      data-source={fact.source}
      data-kind={fact.kind}
      aria-label="Task lead fact"
    >
      <div className="overview-lead-head">
        <span className="overview-lead-source">{fact.sourceLabel}</span>
        <span className="header-spacer" />
        {timestamp === null ? null : (
          <span className="overview-lead-time tabular" title={timestamp.title}>
            {timestamp.text}
          </span>
        )}
      </div>

      <div className="overview-lead-body">
        <strong className="overview-lead-headline">{fact.headline}</strong>
        <p className="overview-lead-text">{fact.text}</p>
      </div>

      {canOpenResult || canOpenSummary || canOpenActivity ? (
        <div className="overview-lead-actions">
          {canOpenResult ? (
            <button
              type="button"
              className="overview-lead-action"
              data-report-trigger="true"
              onClick={() => onOpenReport(task.resultMarkdown ?? "", task.resultRecordedAtMs)}
            >
              阅读完整结果
              <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : null}
          {canOpenSummary ? (
            <button
              type="button"
              className="overview-lead-action"
              data-report-trigger="true"
              onClick={() => onOpenReport(task.harnessSummary ?? "", null)}
            >
              阅读摘要
              <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : null}
          {canOpenActivity ? (
            <button
              type="button"
              className="overview-lead-action overview-lead-action-secondary"
              onClick={onOpenActivity}
            >
              <Activity size={12} strokeWidth={1.75} aria-hidden="true" />
              查看 Activity ({task.activityCount})
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
