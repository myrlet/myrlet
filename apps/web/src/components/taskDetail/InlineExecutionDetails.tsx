import type { ReactNode, RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import { useTaskActivity } from "../../state/useTaskActivity";
import { markdownParagraphs } from "../../model/triage";
import { ActivityTabView } from "./ActivityTabView";

export interface InlineExecutionDetailsProps {
  readonly task: TaskRecord;
  readonly rounds: readonly RoundSummary[];
  readonly clientRef: RefObject<HubClient | null>;
  readonly fallback?: { label: string; text: string; open: () => void };
  readonly activityHint?: ActivityHint | null;
  readonly round?: number;
  readonly roundBar?: ReactNode;
  readonly initialFilter?: "all";
  readonly focusSeq?: number;
  readonly groupNative?: boolean;
  readonly onCopyText: (label: string, text: string) => void;
}

export function InlineExecutionDetails({
  task,
  rounds,
  clientRef,
  activityHint = null,
  fallback,
  round,
  roundBar,
  initialFilter,
  focusSeq,
  groupNative = false,
  onCopyText,
}: InlineExecutionDetailsProps) {
  const activity = useTaskActivity({ taskId: task.id, clientRef });
  useActivityAutoRead(activity, {
    taskId: task.id,
    activityCount: task.activityCount,
    active: true,
    hint: activityHint,
  });

  // Keep the live Activity subscription while offering a useful starting point.
  const empty = round == null && !task.activityCount && !activity.items.length && !activity.loading &&
    !activity.awaitingFirstPage && !activity.error;
  const preview = empty && fallback ? markdownParagraphs(fallback.text)[0] : null;
  return (
    <section className="task-activity-tab-pane raw-logs" aria-label={round != null ? `Round ${round} activity` : "Activity"}>
      {empty && fallback ? (
        <div className="activity-waiting">
          <p role="status" className="text-muted">No activity yet</p>
          {preview && <p className="activity-excerpt">{preview}</p>}
          <button type="button" className="task-section-link" onClick={fallback.open}>
            {fallback.label}
          </button>
        </div>
      ) : <ActivityTabView
        task={task}
        activity={activity}
        rounds={rounds}
        round={round}
        roundBar={roundBar}
        clientRef={clientRef}
        initialFilter={initialFilter}
        focusSeq={focusSeq}
        groupNative={groupNative}
        onCopyText={onCopyText}
      />}
    </section>
  );
}
