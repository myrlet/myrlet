/**
 * Inline expandable Execution Details section inside the Unified Task Panel.
 *
 * Replaces the former modal Raw Logs dialog: expanding this section loads and
 * renders the complete `ActivityTabView` directly in the Task Panel's own
 * scroll container, preserving filters, search, pagination, and copy actions.
 */

import type { RefObject } from "react";
import { ChevronRight } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import { useTaskActivity } from "../../state/useTaskActivity";
import { ActivityTabView } from "./ActivityTabView";

export interface InlineExecutionDetailsProps {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  readonly focusSeq: number | null;
  readonly initialErrors: boolean;
  readonly onCopyText: (label: string, text: string) => void;
  readonly triggerRef?: RefObject<HTMLButtonElement | null>;
  readonly sectionRef?: RefObject<HTMLElement | null>;
}

export function InlineExecutionDetails({
  task,
  clientRef,
  activityHint = null,
  expanded,
  onToggleExpanded,
  focusSeq,
  initialErrors,
  onCopyText,
  triggerRef,
  sectionRef,
}: InlineExecutionDetailsProps) {
  const activity = useTaskActivity({ taskId: task.id, clientRef });
  useActivityAutoRead(activity, {
    taskId: task.id,
    activityCount: task.activityCount,
    active: expanded,
    hint: activityHint,
  });

  const loadedErrorCount = activity.items.filter((item) => item.isError === true).length;

  return (
    <section
      ref={sectionRef}
      className="inline-exec-details"
      data-expanded={expanded ? "true" : undefined}
      aria-label="执行明细"
    >
      <button
        ref={triggerRef}
        type="button"
        className="inline-exec-details-toggle"
        aria-expanded={expanded}
        onClick={onToggleExpanded}
      >
        <ChevronRight size={14} className="inline-exec-chevron" aria-hidden="true" />
        <span className="inline-exec-title">执行明细</span>
        <span className="inline-exec-meta tabular">
          {task.activityCount} 条事件
          {loadedErrorCount > 0 ? (
            <span className="inline-exec-errors"> · {loadedErrorCount} 条错误</span>
          ) : null}
        </span>
        <span className="inline-exec-action">{expanded ? "收起" : "展开"}</span>
      </button>

      {expanded ? (
        <div className="inline-exec-details-body raw-logs">
          {task.harnessSummary?.trim() ? (
            <details className="raw-logs-dialog-summary">
              <summary>Harness 最后消息</summary>
              <p>{task.harnessSummary}</p>
            </details>
          ) : null}
          <ActivityTabView
            task={task}
            activity={activity}
            onCopyText={onCopyText}
            focusSeq={focusSeq}
            initialErrors={initialErrors}
            hideTelemetry
          />
        </div>
      ) : null}
    </section>
  );
}
